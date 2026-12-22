//! What the app window remembers between runs, and the port that it opens.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    net::{Ipv4Addr, TcpListener},
    path::Path,
};

const FILE: &str = "shell.json";
/// Below the ports that Windows hands out by itself.
const PORTS: std::ops::RangeInclusive<u16> = 18563..=18567;

/// A window's place on the desktop, in physical pixels. The size is the content's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Place {
    /// Enough of the title bar is inside `screen` to drag the window.
    fn is_reachable(&self, screen: &Place) -> bool {
        let (left, right) = (
            i64::from(self.x).max(screen.x.into()),
            (i64::from(self.x) + i64::from(self.width))
                .min(i64::from(screen.x) + i64::from(screen.width)),
        );
        right - left >= 100
            && self.y >= screen.y
            && i64::from(self.y) + 40 <= i64::from(screen.y) + i64::from(screen.height)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellState {
    /// The browser storage, and with it the chosen skin, belongs to one port.
    pub port: Option<u16>,
    /// Where the window was when it was not maximised.
    pub place: Option<Place>,
    pub maximised: bool,
    /// The skin's background, so that the next start does not flash in another colour.
    pub background: Option<[u8; 3]>,
    /// The opposite of "Keep running when the window is closed".
    pub quit_on_close: bool,
    /// The notification about running on without a window was shown.
    pub told_about_tray: bool,
}

impl ShellState {
    /// Nothing in this file is worth refusing to start for.
    pub fn load(folder: &Path) -> Self {
        let bytes = match fs::read(folder.join(FILE)) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Self::default(),
            Err(err) => {
                tracing::warn!(error = %err, "unable to read the window settings");
                return Self::default();
            }
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|err| {
            tracing::warn!(error = %err, "the window settings are damaged and start afresh");
            Self::default()
        })
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        fs::create_dir_all(folder)?;
        let temporary = folder.join(format!("{FILE}.{}.tmp", uuid::Uuid::new_v4()));
        let result = fs::write(&temporary, serde_json::to_vec(self)?)
            .and_then(|()| fs::rename(&temporary, folder.join(FILE)));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    /// Listens on the same port as last time. When another program has it, this run uses
    /// another one, and the next run tries the usual port again.
    pub fn listen(&mut self) -> io::Result<TcpListener> {
        self.listen_on(PORTS)
    }

    /// The remembered place if a screen still shows it, or else the middle of `work_area`.
    pub fn place_on(&self, screens: &[Place], work_area: Place, scale: f64) -> Place {
        if let Some(place) = self.place
            && place.width >= 200
            && place.height >= 200
            && screens.iter().any(|screen| place.is_reachable(screen))
        {
            return place;
        }
        let pixels = |size: u32| (f64::from(size) * scale) as u32;
        // The work area has to hold the title bar and the borders as well.
        let width = pixels(1440).min(work_area.width.saturating_sub(pixels(16)));
        let height = pixels(900).min(work_area.height.saturating_sub(pixels(40)));
        Place {
            x: work_area.x + (work_area.width.saturating_sub(width) / 2) as i32,
            y: work_area.y + (work_area.height.saturating_sub(height + pixels(32)) / 2) as i32,
            width,
            height,
        }
    }

    fn listen_on(&mut self, usual: impl Iterator<Item = u16>) -> io::Result<TcpListener> {
        for port in self.port.into_iter().chain(usual).filter(|port| *port != 0) {
            // Besides being in use, a port can be reserved by Windows. Both mean: the next one.
            if let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
                self.port.get_or_insert(port);
                return Ok(listener);
            }
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        // None of the usual ports works here, so this one becomes the usual one.
        self.port = Some(listener.local_addr()?.port());
        Ok(listener)
    }
}

/// Reads an opaque computed colour, such as `rgb(14, 18, 34)`.
pub fn parse_colour(css: &str) -> Option<[u8; 3]> {
    let mut parts = css.strip_prefix("rgb(")?.strip_suffix(')')?.split(", ");
    let mut part = || parts.next()?.parse().ok();
    let colour = [part()?, part()?, part()?];
    parts.next().is_none().then_some(colour)
}

pub fn is_dark([red, green, blue]: [u8; 3]) -> bool {
    u32::from(red) * 299 + u32::from(green) * 587 + u32::from(blue) * 114 < 128_000
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(listener: &TcpListener) -> u16 {
        listener.local_addr().unwrap().port()
    }

    fn free_port() -> u16 {
        port(&TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap())
    }

    #[test]
    fn the_port_stays_the_same_and_comes_back_after_a_conflict() {
        let (first, second) = (free_port(), free_port());
        let mut state = ShellState::default();
        let listener = state.listen_on([first, second].into_iter()).unwrap();
        assert_eq!((port(&listener), state.port), (first, Some(first)));

        // Another program has the port during one run.
        let other = state.listen_on([first, second].into_iter()).unwrap();
        assert_eq!((port(&other), state.port), (second, Some(first)));
        drop((listener, other));
        let again = state.listen_on([second].into_iter()).unwrap();
        assert_eq!(port(&again), first);
    }

    #[test]
    fn a_port_is_found_and_kept_when_the_usual_ones_are_taken() {
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut state = ShellState::default();
        let listener = state.listen_on([port(&taken)].into_iter()).unwrap();
        assert!(listener.local_addr().unwrap().ip().is_loopback());
        assert_eq!(state.port, Some(port(&listener)));
    }

    #[test]
    fn the_file_survives_a_round_trip_and_damage() {
        let folder =
            std::env::temp_dir().join(format!("bindiggity-shell-{}", uuid::Uuid::new_v4()));
        assert_eq!(ShellState::load(&folder), ShellState::default());
        let state = ShellState {
            port: Some(18564),
            ..Default::default()
        };
        state.save(&folder).unwrap();
        state.save(&folder).unwrap();
        assert_eq!(ShellState::load(&folder), state);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        for damaged in ["", "{\"port\":", "{\"port\":70000}"] {
            fs::write(folder.join(FILE), damaged).unwrap();
            assert_eq!(ShellState::load(&folder), ShellState::default());
        }
        // A newer version may have written more.
        fs::write(folder.join(FILE), r#"{"port":18564,"later":true}"#).unwrap();
        assert_eq!(ShellState::load(&folder), state);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_window_returns_to_its_place_unless_that_screen_is_gone() {
        let place = |x, y, width, height| Place {
            x,
            y,
            width,
            height,
        };
        let (left, right) = (place(0, 0, 1920, 1080), place(1920, 0, 2560, 1440));
        let work_area = place(0, 0, 1920, 1040);
        let mut state = ShellState::default();
        let first = state.place_on(&[left], work_area, 1.0);
        assert_eq!(first, place(240, 54, 1440, 900));

        // On a small screen at 150%, the window fits with its frame.
        let small = state.place_on(&[left], work_area, 1.5);
        assert_eq!((small.width, small.height), (1896, 980));
        assert!(small.y >= 0 && small.y + small.height as i32 <= 1040);

        state.place = Some(place(2500, 100, 1200, 800));
        assert_eq!(
            Some(state.place_on(&[left, right], work_area, 1.0)),
            state.place
        );
        assert_eq!(state.place_on(&[left], work_area, 1.0), first);
        // Minimised windows and damaged files.
        for lost in [
            place(-32000, -32000, 1200, 800),
            place(10, 10, 0, 0),
            place(i32::MAX, i32::MIN, u32::MAX, u32::MAX),
        ] {
            state.place = Some(lost);
            assert_eq!(state.place_on(&[left, right], work_area, 1.0), first);
        }
    }

    #[test]
    fn colours_come_only_as_plain_numbers() {
        assert_eq!(parse_colour("rgb(14, 18, 34)"), Some([14, 18, 34]));
        for other in [
            "rgba(0, 0, 0, 0)",
            "rgb(1, 2)",
            "rgb(1, 2, 3, 4)",
            "rgb(256, 0, 0)",
            "x",
        ] {
            assert_eq!(parse_colour(other), None, "{other}");
        }
        assert!(is_dark([14, 18, 34]) && !is_dark([242, 243, 248]));
    }
}
