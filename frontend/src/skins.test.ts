import { createHash } from "node:crypto";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  type AppearancePreferences, SKINS, applyAppearanceToDocument, defaultAppearancePreferences,
  loadAppearancePreferences, resolvePaletteTokens, saveAppearancePreferences,
} from "./skins";
import { THEMES, contrastRatio } from "./themes";

const custom: AppearancePreferences = {
  skin: "futuristic", palette: "paper-light", density: "compact", fontScale: "125",
  showFileTypeIcons: false, showItemCounts: false,
};

describe("appearance preferences", () => {
  beforeEach(() => {
    const values = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: vi.fn((key: string) => values.get(key) ?? null),
      setItem: vi.fn((key: string, value: string) => { values.set(key, value); }),
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    const root = document.documentElement;
    for (const key of ["skin", "theme", "scheme", "palette", "density", "fontScale", "fileTypeIcons", "itemCounts"]) {
      delete root.dataset[key];
    }
    root.removeAttribute("style");
  });

  it("loads legacy theme and density when the new keys are absent", () => {
    localStorage.setItem("schmoozenet.theme", "forest-ink");
    localStorage.setItem("schmoozenet.density", "spacious");
    expect(loadAppearancePreferences()).toEqual({
      ...defaultAppearancePreferences(), palette: "forest-ink", density: "spacious",
    });
  });

  it("prefers BinDiggity keys, including palette over the earlier theme key", () => {
    localStorage.setItem("schmoozenet.theme", "forest-ink");
    localStorage.setItem("schmoozenet.density", "spacious");
    localStorage.setItem("bindiggity.theme", "paper-light");
    localStorage.setItem("bindiggity.density", "compact");
    expect(loadAppearancePreferences()).toMatchObject({ palette: "paper-light", density: "compact" });
    localStorage.setItem("bindiggity.palette", "skin-light");
    expect(loadAppearancePreferences()).toMatchObject({ palette: "skin-light", density: "compact" });
  });

  it.each(Object.keys(custom) as (keyof AppearancePreferences)[])("defaults only invalid %s", key => {
    saveAppearancePreferences(custom);
    expect(loadAppearancePreferences()).toEqual(custom);
    localStorage.setItem(`bindiggity.${key}`, "invalid");
    expect(loadAppearancePreferences()).toEqual({ ...custom, [key]: defaultAppearancePreferences()[key] });
  });

  it.each([
    { readFails: true, writeFails: false }, { readFails: false, writeFails: true },
    { readFails: true, writeFails: true },
  ])("applies session changes with readFails=$readFails and writeFails=$writeFails", ({ readFails, writeFails }) => {
    localStorage.setItem("bindiggity.density", "spacious");
    const unavailable = () => { throw new DOMException("Storage unavailable", "SecurityError"); };
    if (readFails) vi.mocked(window.localStorage.getItem).mockImplementation(unavailable);
    if (writeFails) vi.mocked(window.localStorage.setItem).mockImplementation(unavailable);

    const loaded = loadAppearancePreferences();
    expect(loaded).toEqual(readFails ? defaultAppearancePreferences() : { ...defaultAppearancePreferences(), density: "spacious" });
    applyAppearanceToDocument(loaded);
    expect(document.documentElement.dataset.density).toBe(loaded.density);
    expect(() => saveAppearancePreferences(custom)).not.toThrow();
    applyAppearanceToDocument(custom);
    expect(document.documentElement.dataset).toMatchObject({
      skin: custom.skin, palette: custom.palette, density: custom.density, fontScale: custom.fontScale,
      theme: custom.palette, scheme: "light", fileTypeIcons: "false", itemCounts: "false",
    });
    expect(document.documentElement.style.getPropertyValue("--font-scale")).toBe("1.25");
  });
});

describe("skin palettes", () => {
  it.each(["light", "dark"] as const)("resolves distinct skin-%s tokens for each of the five skins", scheme => {
    const palettes = SKINS.map(skin => {
      const { scheme: resolvedScheme, paletteId, ...tokens } = resolvePaletteTokens(skin.id, `skin-${scheme}`);
      expect(resolvedScheme).toBe(scheme);
      expect(paletteId).toBe(`${skin.id}-${scheme}`);
      expect(tokens).toEqual(skin[scheme]);
      return JSON.stringify(tokens);
    });
    expect(SKINS).toHaveLength(5);
    expect(new Set(palettes).size).toBe(5);
  });

  it.each(THEMES)("preserves the curated $id palette across skin changes", theme => {
    for (const skin of SKINS) {
      expect(resolvePaletteTokens(skin.id, theme.id)).toEqual({
        ...theme.tokens, scheme: theme.scheme, paletteId: theme.id,
      });
    }
  });

  describe.each(SKINS)("$name contrast", skin => {
    it.each(["light", "dark"] as const)("meets the text and focus thresholds in %s mode", scheme => {
      const tokens = resolvePaletteTokens(skin.id, `skin-${scheme}`);
      const pairs = [
        ["text", "bg", 4.5], ["text", "surface", 4.5], ["text", "surfaceAlt", 4.5],
        ["muted", "bg", 4.5], ["muted", "surface", 4.5], ["accentText", "accent", 4.5],
        ["danger", "surface", 4.5], ["success", "surface", 4.5], ["warning", "surface", 4.5],
        ["muted", "surfaceAlt", 4.5],
        ["accent", "bg", 3], ["accent", "surface", 3], ["accent", "surfaceAlt", 3],
      ] as const;
      for (const [foreground, background, minimum] of pairs) {
        expect(contrastRatio(tokens[foreground], tokens[background]), `${foreground} on ${background}`)
          .toBeGreaterThanOrEqual(minimum);
      }
    });
  });
});

function runtimeFiles(root: string, dir: string): string[] {
  return readdirSync(join(root, dir), { withFileTypes: true }).flatMap(entry => {
    const path = `${dir}/${entry.name}`;
    return entry.isDirectory() ? runtimeFiles(root, path) : [path];
  });
}

function imageDimensions(path: string, data: Buffer): number[] {
  if (path.endsWith(".png")) return [data.readUInt32BE(16), data.readUInt32BE(20)];
  if (path.endsWith(".ico")) {
    // The manifest records the largest embedded icon.
    const icons = Array.from({ length: data.readUInt16LE(4) }, (_, i) => {
      const offset = 6 + 16 * i;
      return [data[offset] || 256, data[offset + 1] || 256];
    });
    return icons.sort(([w, h], [v, k]) => v * k - w * h)[0];
  }
  switch (data.toString("ascii", 12, 16)) {
    case "VP8 ": return [data.readUInt16LE(26) & 0x3fff, data.readUInt16LE(28) & 0x3fff];
    case "VP8X": return [1 + data.readUIntLE(24, 3), 1 + data.readUIntLE(27, 3)];
    case "VP8L": {
      const bits = data.readUInt32LE(21);
      return [1 + (bits & 0x3fff), 1 + ((bits >>> 14) & 0x3fff)];
    }
    default: throw new Error(`Unknown image format for ${path}`);
  }
}

it("maps every runtime branding file to one budgeted, verified manifest entry", () => {
  const root = resolve(__dirname, "../..");
  const branding = "frontend/public/branding";
  const csv = readFileSync(join(root, "docs/assets/branding/runtime-manifest.csv"), "utf8");
  const [header, ...rows] = csv.trimEnd().split(/\r?\n/);
  expect(header).toBe("runtime_path,source_master,width,height,bytes,budget_bytes,sha256,approved_placement");
  expect(rows).toHaveLength(19);
  const paths = rows.map(row => {
    const [path, master, width, height, bytes, declaredBudget, sha256, ...placement] = row.split(",");
    expect(master).toMatch(/^docs\/assets\/branding\//);
    expect(statSync(join(root, master)).isFile(), master).toBe(true);
    expect(placement.join(",").trim(), path).not.toBe("");
    const data = readFileSync(join(root, path));
    expect(imageDimensions(path, data), path).toEqual([Number(width), Number(height)]);
    expect(createHash("sha256").update(data).digest("hex"), path).toBe(sha256);
    expect(data.byteLength, path).toBe(Number(bytes));
    const largeArt = path.startsWith(`${branding}/illustrations/`) || path === `${branding}/logos/splash-1600x900.webp`;
    const budget = largeArt ? 120_000 : 30_000;
    expect(Number(declaredBudget), path).toBe(budget);
    expect(data.byteLength, path).toBeLessThanOrEqual(budget);
    return path;
  });
  expect(paths.sort()).toEqual(runtimeFiles(root, branding).sort());
});

it("leaves the mascot out of the logo in exactly the skins that show it in the navigation", () => {
  const css = (name: string) => readFileSync(resolve(__dirname, "styles", name), "utf8");
  const skins = (text: string) => [...text.matchAll(/data-skin="([^"]+)"/g)].map(match => match[1]).sort();
  const hidden = [...css("skins.css").matchAll(/^:root\[data-skin="[^"]+"\] \.rail-mascot \{ display: none; \}$/gm)].flatMap(rule => skins(rule[0]));
  const excepted = css("layout.css").match(/:root:not\((.+)\) .+ \.brand-logo-word \{ display: block; \}/)![1];
  expect(hidden).toHaveLength(3);
  expect(skins(excepted)).toEqual(hidden.sort());
});

it("gives the left bar and the top bar light colors in every skin with a light palette", () => {
  const css = readFileSync(resolve(__dirname, "styles/skins.css"), "utf8");
  expect(css).toMatch(/^:root\[data-scheme="light"\] :is\(\.nav-rail, \.top-bar\) \{\r?\n  --chrome-bg: var\(--surface\);.* --chrome-text: var\(--text\);/m);
  // A skin that paints its bar by hand needs a second rule for light colors.
  const painted = (bar: string, light = "") => [...css.matchAll(new RegExp(`^:root\\[data-skin="([^"]+)"\\]${light} \\.${bar} \\{[^}]*background:`, "gm"))].map(rule => rule[1]).sort();
  expect(painted("nav-rail")).toEqual(["futuristic", "retro-90s", "retro-futuristic"]);
  expect(painted("top-bar")).toEqual(["futuristic", "retro-90s"]);
  for (const bar of ["nav-rail", "top-bar"]) expect(painted(bar, '\\[data-scheme="light"\\]')).toEqual(painted(bar));
});

it("fills the whole top bar of '90s Retro", () => {
  const css = readFileSync(resolve(__dirname, "styles/skins.css"), "utf8");
  const scene = css.match(/^:root\[data-skin="retro-90s"\] \.top-bar::before \{[^}]*\}/m)![0];
  expect(scene).toMatch(/position: absolute; inset: 0;/);
  expect(scene).toMatch(/repeat-x/);
  expect(css).not.toMatch(/data-skin="retro-90s"\][^{]*\.top-bar::before \{[^}]*\bwidth:/);
});

it("draws the stripes of Retro-Futuristic as one band through the top bar, the banner and the bottom bar", () => {
  const css = (name: string) => readFileSync(resolve(__dirname, "styles", name), "utf8");
  // Tied to the window, so that each of them shows its part of the same picture.
  expect(css("skins.css")).toMatch(/--cassette: linear-gradient\([^;]* fixed;/);
  expect(css("skins.css")).toMatch(/\.top-bar::before, [^{]*\.status-footer::after \{[^}]*inset: 0;[^}]*background: var\(--cassette\);/);
  expect(css("home.css")).toMatch(/retro-futuristic"\] \.home-hero::before \{[^}]*inset: 0; background: var\(--cassette\);/);
});

it("shows the version that the server has", () => {
  const root = resolve(__dirname, "../..");
  const server = readFileSync(join(root, "Cargo.toml"), "utf8").match(/^version = "(.+)"$/m)![1];
  expect(JSON.parse(readFileSync(join(root, "frontend/package.json"), "utf8")).version).toBe(server);
});
