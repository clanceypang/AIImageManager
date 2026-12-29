import { describe, expect, it } from "vitest";
import {
  characterMatches,
  filterCharacters,
  pinyinIndex,
} from "./charSearch";

const chars = [
  { name: "美杜莎", display_name: "美杜莎女王", count: 5 },
  { name: "云韵", display_name: "", count: 9 },
  { name: "曾晴", display_name: "", count: 2 },
  { name: "欧阳娜娜", display_name: "", count: 1 },
  { name: "Alice", display_name: "", count: 3 },
];

describe("character search (name / pinyin / initials)", () => {
  it("builds full pinyin and initials, including polyphonic surnames and Latin names", () => {
    expect(pinyinIndex("美杜莎")).toEqual({ full: "meidusha", initials: "mds" });
    expect(pinyinIndex("云韵")).toEqual({ full: "yunyun", initials: "yy" });
    expect(pinyinIndex("曾晴")).toEqual({ full: "zengqing", initials: "zq" });
    expect(pinyinIndex("欧阳娜娜")).toEqual({ full: "ouyangnana", initials: "oynn" });
    expect(pinyinIndex("Alice")).toEqual({ full: "alice", initials: "a" });
  });

  it("matches by name, display name, full pinyin and initials", () => {
    expect(characterMatches(chars[0], "美杜")).toBe(true);
    expect(characterMatches(chars[0], "女王")).toBe(true);
    expect(characterMatches(chars[0], "meidusha")).toBe(true);
    expect(characterMatches(chars[0], "mei du sha")).toBe(true);
    expect(characterMatches(chars[0], "mds")).toBe(true);
    expect(characterMatches(chars[2], "zeng")).toBe(true);
    expect(characterMatches(chars[2], "zq")).toBe(true);
    expect(characterMatches(chars[4], "ali")).toBe(true);
    expect(characterMatches(chars[1], "mds")).toBe(false);
  });

  it("pins recently used characters first and ranks prefix matches", () => {
    const q = filterCharacters(chars, "", ["云韵"]);
    expect(q[0].name).toBe("云韵");
    const byInitials = filterCharacters(chars, "mds", []);
    expect(byInitials.map((c) => c.name)).toEqual(["美杜莎"]);
    const byPrefix = filterCharacters(chars, "yun", []);
    expect(byPrefix[0].name).toBe("云韵");
    const byLatin = filterCharacters(chars, "al", []);
    expect(byLatin[0].name).toBe("Alice");
    const none = filterCharacters(chars, "zzzz");
    expect(none).toEqual([]);
  });
});
