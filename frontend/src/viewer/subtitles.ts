import type { SubtitleTrackDto } from "../contracts";

/** Containers may use the older library codes, which browsers do not know. */
const LIBRARY_CODES: Record<string, string> = {
  alb: "sq", arm: "hy", baq: "eu", bur: "my", chi: "zh", cze: "cs", dut: "nl", fre: "fr", geo: "ka", ger: "de", gre: "el", ice: "is",
  mac: "mk", may: "ms", per: "fa", rum: "ro", slo: "sk", tib: "bo", wel: "cy",
};

/** The shortest code of a language, so that "en", "eng" and "en-US" from different files compare equal. */
export function languageCode(language: string | null): string | null {
  if (!language) return null;
  const code = language.toLowerCase().split("-")[0];
  try { return Intl.getCanonicalLocales(LIBRARY_CODES[code] ?? code)[0] ?? null; } catch { return null; }
}

function languageName(language: string): string {
  const code = LIBRARY_CODES[language.toLowerCase()] ?? language;
  try { return new Intl.DisplayNames(["en"], { type: "language" }).of(code) ?? language; } catch { return language; }
}

/** All of it is untrusted text, and is only ever shown as text. */
export function trackLabel(track: SubtitleTrackDto): string {
  if (track.file) return `From file: ${track.file}`;
  const language = track.language ? languageName(track.language) : null;
  return [language ?? track.title ?? `Track ${track.id.slice(1)}`, language ? track.title : null, track.forced ? "forced" : null]
    .filter(Boolean).join(", ");
}

const KEY = "bindiggity.subtitles";
/** The language chosen last, or null for no subtitles. */
export function savedLanguage(): string | null {
  try { return localStorage.getItem(KEY) || null; } catch { return null; }
}
export function saveLanguage(language: string | null) {
  try {
    if (language) localStorage.setItem(KEY, language); else localStorage.removeItem(KEY);
  } catch { /* Storage may be disabled. */ }
}

/** The track for a language. One with only the foreign parts is the last resort. */
export function trackFor(tracks: readonly SubtitleTrackDto[], language: string | null): SubtitleTrackDto | null {
  if (!language) return null;
  const same = tracks.filter(track => track.playable && languageCode(track.language) === language);
  return same.find(track => !track.forced) ?? same[0] ?? null;
}
