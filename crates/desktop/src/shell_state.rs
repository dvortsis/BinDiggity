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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellState {
    /// The browser storage, and with it the chosen skin, belongs to one port.
    pub port: Option<u16>,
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
        let state = ShellState { port: Some(18564) };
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
}
