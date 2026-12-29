import { PINYIN_DATA } from "./pinyinData";

/**
 * Character search helpers: name / display name / full pinyin / initials,
 * with a recent-use list (pinned first) for keyboard selection.
 */

let dict: Map<string, string> | null = null;

function pinyinMap(): Map<string, string> {
  if (dict) return dict;
  const m = new Map<string, string>();
  if (PINYIN_DATA) {
    for (const entry of PINYIN_DATA.split("|")) {
      if (entry.length < 2) continue;
      const ch = entry[0];
      const py = entry.slice(1);
      m.set(ch, py);
    }
  }
  dict = m;
  return m;
}

/** Common polyphonic surnames: [full pinyin, initials]. Default pypinyin
 * readings often pick the given-name pronunciation (e.g. 曾 -> ceng). */
const SURNAME_OVERRIDES: Record<string, [string, string]> = {
  曾: ["zeng", "z"],
  单: ["shan", "s"],
  仇: ["qiu", "q"],
  解: ["xie", "x"],
  区: ["ou", "o"],
  朴: ["piao", "p"],
  查: ["zha", "z"],
  翟: ["zhai", "z"],
  繁: ["po", "p"],
  员: ["yun", "y"],
  尉: ["yu", "y"],
  乐: ["yue", "y"],
  覃: ["qin", "q"],
  缪: ["miao", "m"],
  秘: ["bi", "b"],
  盖: ["ge", "g"],
  召: ["shao", "s"],
  折: ["she", "s"],
  都: ["du", "d"],
  隗: ["wei", "w"],
  重: ["chong", "c"],
  长: ["chang", "c"],
  万俟: ["moqi", "mq"],
  尉迟: ["yuchi", "yc"],
  长孙: ["zhangsun", "zs"],
  慕容: ["murong", "mr"],
  司马: ["sima", "sm"],
  诸葛: ["zhuge", "zg"],
  上官: ["shangguan", "sg"],
  欧阳: ["ouyang", "oy"],
  令狐: ["linghu", "lh"],
  皇甫: ["huangfu", "hf"],
  东方: ["dongfang", "df"],
  独孤: ["dugu", "dg"],
  端木: ["duanmu", "dm"],
  公孙: ["gongsun", "gs"],
  宇文: ["yuwen", "yw"],
  轩辕: ["xuanyuan", "xy"],
  夏侯: ["xiahou", "xh"],
  钟离: ["zhongli", "zl"],
  百里: ["baili", "bl"],
  呼延: ["huyan", "hy"],
  澹台: ["tantai", "tt"],
  公冶: ["gongye", "gy"],
  宗政: ["zongzheng", "zz"],
  濮阳: ["puyang", "py"],
  淳于: ["chunyu", "cy"],
  单于: ["chanyu", "cy"],
  太叔: ["taishu", "ts"],
  申屠: ["shentu", "st"],
  公羊: ["gongyang", "gy"],
  闻人: ["wenren", "wr"],
  赫连: ["helian", "hl"],
};

export interface NameIndex {
  full: string;
  initials: string;
}

/** Full pinyin (no tone) + initials for a mixed Chinese/Latin label. */
export function pinyinIndex(raw: string): NameIndex {
  const name = (raw ?? "").trim();
  const map = pinyinMap();
  let full = "";
  let initials = "";
  let i = 0;
  // Multi-char surname overrides first.
  let matchedPrefix = 0;
  for (const key of Object.keys(SURNAME_OVERRIDES).sort((a, b) => b.length - a.length)) {
    if (key.length > 1 && name.startsWith(key)) {
      const [py, ini] = SURNAME_OVERRIDES[key];
      full += py;
      initials += ini;
      i = key.length;
      matchedPrefix = key.length;
      break;
    }
  }
  for (; i < name.length; i++) {
    const ch = name[i];
    if (/[A-Za-z0-9]/.test(ch)) {
      const lower = ch.toLowerCase();
      full += lower;
      if (i === matchedPrefix) initials += lower;
      else if (i > 0 && !/[A-Za-z0-9]/.test(name[i - 1])) initials += lower;
      continue;
    }
    if (i === 0 && SURNAME_OVERRIDES[ch]) {
      const [py, ini] = SURNAME_OVERRIDES[ch];
      full += py;
      initials += ini;
      continue;
    }
    const py = map.get(ch);
    if (py) {
      full += py;
      initials += py[0] ?? "";
    } else if (/[\u4e00-\u9fff]/.test(ch)) {
      // Unknown rare character: keep searching by the character itself only.
    } else if (!/\s/.test(ch)) {
      // punctuation ignored
    }
  }
  return { full, initials };
}

function norm(s: string): string {
  return (s ?? "").trim().toLowerCase().replace(/\s+/g, "");
}

export interface SearchableChar {
  name: string;
  display_name?: string;
  count?: number;
}

/** Does this character match the query by name, display name, pinyin or initials? */
export function characterMatches(c: SearchableChar, query: string): boolean {
  const q = norm(query);
  if (!q) return true;
  const fields = [c.name, c.display_name ?? ""].filter((s) => s.trim() !== "");
  for (const f of fields) {
    const lower = norm(f);
    if (lower.includes(q)) return true;
    const idx = pinyinIndex(f);
    if (idx.full.includes(q) || idx.initials.includes(q)) return true;
  }
  return false;
}

/** Sort characters: recent (if query matches) first, then relevance, then count. */
export function filterCharacters<T extends SearchableChar>(
  chars: T[],
  query: string,
  recent: string[] = [],
): T[] {
  const q = norm(query);
  const recentSet = new Map(recent.map((n, i) => [n, i]));
  const matched = chars.filter((c) => characterMatches(c, query));
  const score = (c: T): number => {
    const r = recentSet.get(c.name);
    if (r !== undefined) return 0 + r * 0.001;
    if (!q) return 100;
    const lowerName = norm(c.name);
    const lowerDisplay = norm(c.display_name ?? "");
    if (lowerName === q || lowerDisplay === q) return 1;
    if (lowerName.startsWith(q) || lowerDisplay.startsWith(q)) return 2;
    const idx = pinyinIndex(c.name);
    if (idx.full.startsWith(q) || idx.initials.startsWith(q)) return 3;
    const didx = pinyinIndex(c.display_name ?? "");
    if (didx.full.startsWith(q) || didx.initials.startsWith(q)) return 4;
    return 10;
  };
  return matched.sort((a, b) => {
    const sa = score(a);
    const sb = score(b);
    if (sa !== sb) return sa - sb;
    const ca = a.count ?? 0;
    const cb = b.count ?? 0;
    if (ca !== cb) return cb - ca;
    return a.name.localeCompare(b.name, "zh-CN");
  });
}

const RECENT_KEY = "aiimage.recent_chars";
const RECENT_MAX = 8;

export function loadRecentChars(): string[] {
  try {
    const raw = localStorage.getItem(RECENT_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((x): x is string => typeof x === "string").slice(0, RECENT_MAX);
  } catch {
    return [];
  }
}

export function touchRecentChar(name: string): string[] {
  const cur = loadRecentChars().filter((n) => n !== name);
  const next = [name, ...cur].slice(0, RECENT_MAX);
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    // ignore storage failures
  }
  return next;
}
