import { expect, it } from "vitest";
import { fitGroupName, shortGroupName } from "./groupNames";

const upTo = (letters: number) => (text: string) => text.length <= letters;

it("shortens the first parts of a name, one more each time that space gets tighter", () => {
  const name = "alt.binaries.pictures.trains";
  expect([28, 27, 25, 18, 12].map(space => fitGroupName(name, [], upTo(space)))).toEqual([
    "alt.binaries.pictures.trains", "a.binaries.pictures.trains", "a.b.pictures.trains", "a.b.p.trains", "a.b.p.trains"]);
});

it("keeps names apart that would look the same", () => {
  const known = ["alt.binaries.sounds.nature", "alt.binaries.series.nature", "alt.binaries.sound.nature", "alt.binaries.maps"];
  expect(known.map(name => shortGroupName(name, 3, known))).toEqual(["a.b.sounds.nature", "a.b.se.nature", "a.b.sound.nature", "a.b.maps"]);
  expect(shortGroupName("alt.alpha.events", 2, ["alt.alpha.events", "alt.beta.events", "art.alpha.events"])).toBe("al.a.events");
});

it("cuts the middle of the last part only when nothing else is left", () => {
  expect(fitGroupName("alt.binaries.documentaries", [], upTo(12))).toBe("a.b.docu…ies");
  expect(fitGroupName("alt.binaries.documentaries", [], upTo(3))).toBe("a.b.documentaries");
  expect(shortGroupName("local", 3)).toBe("local");
});
