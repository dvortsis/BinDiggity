import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, it } from "vitest";
import { SKINS } from "./skins";
import { contrastRatio } from "./themes";

const sheet = (file: string) => readFileSync(join(__dirname, file), "utf8");
const css = sheet("styles.css");
const tokens = sheet("styles/tokens.css");
const skins = sheet("styles/skins.css");

// Evaluate the sRGB tint from the actual stylesheet, including changes to its percentage.
function tint(role: "accent" | "warning", foreground: string, surface: string) {
  const rule = tokens.split("--" + role + "-soft:")[1].split(";")[0];
  const share = Number(rule.match(/(\d+)%/)![1]) / 100;
  return "#" + [1, 3, 5].map(at => {
    const channel = (color: string) => parseInt(color.slice(at, at + 2), 16);
    return Math.round(channel(foreground) * share + channel(surface) * (1 - share)).toString(16).padStart(2, "0");
  }).join("");
}

for (const skin of SKINS) {
  it.each(["light", "dark"] as const)(skin.name + " %s keeps warnings, queue labels and focus legible", scheme => {
    const { text, warning, surface, surfaceAlt, accent } = skin[scheme];
    const picked = tint("accent", accent, surface);
    const retro = skin.id === "retro-90s";
    const ink = retro ? skins.match(/\.tone-warning, \.badge-warning\) \{ color: (#[\da-f]+)/i)![1] : warning;
    const fill = retro ? skins.match(/\.tone-warning, \.badge-warning\) \{ background: (#[\da-f]+)/i)![1] : tint("warning", warning, surface);
    expect(contrastRatio(ink, fill)).toBeGreaterThanOrEqual(4.5);
    for (const background of [surface, surfaceAlt, picked]) {
      expect(contrastRatio(text, background)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(accent, background)).toBeGreaterThanOrEqual(3);
    }
  });
}

it("allows badges and branch actions to reflow and keeps forced-color boundaries and focus", () => {
  expect(css).toMatch(/\.cell-status, \.card-evidence\s*\{[^}]*flex-wrap:\s*wrap/);
  expect(css).toMatch(/\.card-evidence\) \.badge\s*\{[^}]*white-space:\s*normal;[^}]*overflow-wrap:\s*anywhere/);
  expect(css).toMatch(/\.thread-line \.thread-toggle\s*\{[^}]*flex-wrap:\s*wrap/);
  expect(css).toMatch(/\.combined-members \.pill\s*\{[^}]*max-width:\s*100%;[^}]*white-space:\s*normal/);
  expect(css).toMatch(/\.combination\[data-picked\], \.state-queued\s*\{[^}]*background: var\(--accent-soft\); color: var\(--text\)/);
  const forced = css.split("@media (forced-colors: active)").at(-1)!;
  expect(forced).toMatch(/badge-warning.*state-queued.*combination.*combined-members[^}]*border-color: CanvasText/);
  expect(forced).toMatch(/:focus-visible\s*\{[^}]*outline: 2px solid Highlight/);
});
