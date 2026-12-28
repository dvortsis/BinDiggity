import type { CSSProperties } from "react";
import { PALETTES, type Palette } from "../palettes";
import { FONT_SCALES, SKINS, defaultAppearancePreferences, resolvePaletteTokens, type AppearancePreferences, type FontScale } from "../skins";
import { CheckIcon } from "./Icons";

const LIGHT = PALETTES.filter(palette => palette.scheme === "light");
const DARK = PALETTES.filter(palette => palette.scheme === "dark");
const DENSITIES = [["compact", "Compact"], ["comfortable", "Comfortable"], ["spacious", "Spacious"]] as const;

/** All curated palettes as `<option>`s, for a short list of colors in a menu. */
export function PaletteOptions() {
  return <>
    <optgroup label="Light palettes">{LIGHT.map(palette => <option key={palette.id} value={palette.id}>{palette.name}</option>)}</optgroup>
    <optgroup label="Dark palettes">{DARK.map(palette => <option key={palette.id} value={palette.id}>{palette.name}</option>)}</optgroup>
  </>;
}

/** A palette drawn in its own colors. The mark for "chosen" is an outline around the card, so that it can't be taken for a color of the palette. */
export function PaletteSwatch({ palette, selected, onSelect }: { palette: Palette; selected: boolean; onSelect: () => void }) {
  const { tokens } = palette;
  return <button type="button" className="theme-swatch" aria-pressed={selected} onClick={onSelect} style={{ background: tokens.surface, color: tokens.text }}>
    {selected && <CheckIcon size={16} />}
    <span className="swatch-chips" aria-hidden="true">{[tokens.bg, tokens.surfaceAlt, tokens.accent, tokens.muted, tokens.danger].map((color, i) =>
      <span key={i} style={{ background: color }} />)}</span>
    {palette.name}</button>;
}

export interface AppearanceProps {
  appearance: AppearancePreferences;
  onAppearanceChange: (patch: Partial<AppearancePreferences>) => void;
}

/** The page "Appearance": skin, colors and display. Each choice applies at once and is kept, so there is no Save button. */
export function AppearanceSettings({ appearance, onAppearanceChange: change }: AppearanceProps) {
  const scheme = resolvePaletteTokens(appearance.skin, appearance.palette).scheme;
  return <div className="settings-stack">
    <section className="panel"><h2>Skin</h2>
      <div className="skin-gallery" data-scheme={scheme}>{SKINS.map(skin => {
        const colors = skin[scheme];
        const style = { "--surface": colors.surface, "--surface-alt": colors.surfaceAlt, "--border": colors.border, "--accent": colors.accent, "--bg": colors.bg } as CSSProperties;
        return <button type="button" className="skin-card" key={skin.id} aria-pressed={appearance.skin === skin.id} title={skin.description} onClick={() => change({ skin: skin.id })}>
          <span aria-hidden="true" className="skin-preview-mini" data-skin={skin.id} style={style}>
            <span className="mini-rail" /><span className="mini-header" /><span className="mini-results"><i /><i /><i /></span></span>
          <strong>{skin.name}</strong></button>;
      })}</div></section>
    <section className="panel"><h2>Colors</h2><p className="panel-lead">Use the skin’s own colors, or pick a palette for every skin.</p>
      <h3>The skin’s own colors</h3>
      <div className="row-inline">{(["skin-light", "skin-dark"] as const).map(palette =>
        <button type="button" key={palette} aria-pressed={appearance.palette === palette} onClick={() => change({ palette })}>{palette === "skin-light" ? "Light" : "Dark"}</button>)}</div>
      {([["Light", LIGHT], ["Dark", DARK]] as const).map(([label, palettes]) => <section key={label}><h3>{label} palettes</h3>
        <div className="theme-gallery">{palettes.map(palette => <PaletteSwatch key={palette.id} palette={palette}
          selected={appearance.palette === palette.id} onSelect={() => change({ palette: palette.id })} />)}</div></section>)}</section>
    <section className="panel"><h2>Display</h2><div className="field-row">
      <label>Density <select value={appearance.density} onChange={e => change({ density: e.target.value as AppearancePreferences["density"] })}>
        {DENSITIES.map(([id, label]) => <option key={id} value={id}>{label}</option>)}</select></label>
      <label>Text size <select value={appearance.fontScale} onChange={e => change({ fontScale: e.target.value as FontScale })}>
        {Object.keys(FONT_SCALES).map(scale => <option key={scale} value={scale}>{scale}%</option>)}</select></label>
      <label className="check-row"><input type="checkbox" checked={appearance.showTypeIcons} onChange={e => change({ showTypeIcons: e.target.checked })} /> Type icons</label>
      <label className="check-row"><input type="checkbox" checked={appearance.showItemCounts} onChange={e => change({ showItemCounts: e.target.checked })} /> Item counts in the navigation</label>
    </div></section>
    <div className="row-inline"><button type="button" onClick={() => change(defaultAppearancePreferences())}>Reset all appearance settings</button></div>
  </div>;
}
