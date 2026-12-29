import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Plus, Search } from "lucide-react";
import CharacterAvatar from "./CharacterAvatar";
import { displayName, fmtCount } from "@/lib/format";

import {
  filterCharacters,
  loadRecentChars,
  touchRecentChar,
} from "@/lib/charSearch";

export interface PickerChar {
  name: string;
  display_name?: string;
  count?: number;
  cover_hash?: string | null;
}

interface Props {
  chars: PickerChar[];
  value?: string | null;
  onChange?: (name: string) => void;
  /** Called when a choice is committed (click/Enter). */
  onPick?: (name: string) => void;
  placeholder?: string;
  allowCreate?: boolean;
  autoFocus?: boolean;
  disabled?: boolean;
  className?: string;
  inputId?: string;
  ariaLabel?: string;
}

/**
 * Searchable character picker: matches name / display name / full pinyin /
 * initials, pins recently used characters, supports arrow keys + Enter and
 * (optionally) creating a new person by typing a fresh name.
 */
export default function CharacterPicker({
  chars,
  value,
  onChange,
  onPick,
  placeholder = "搜索人物名 / 拼音 / 首字母…",
  allowCreate = true,
  autoFocus = false,
  disabled = false,
  className = "",
  inputId,
  ariaLabel = "选择人物",
}: Props) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState(value ?? "");
  const [recent, setRecent] = useState<string[]>(() => loadRecentChars());
  const [active, setActive] = useState(0);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) setQuery(value ?? "");
  }, [value, open]);

  useEffect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      if (boxRef.current && !boxRef.current.contains(e.target as Node)) {
        setOpen(false);
        setQuery(value ?? "");
      }
    };
    document.addEventListener("mousedown", onDoc);
    return () => document.removeEventListener("mousedown", onDoc);
  }, [open, value]);

  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!open || disabled) return;
    const place = () => {
      const anchor = inputRef.current?.getBoundingClientRect();
      if (!anchor || !list.current) return;
      const below = innerHeight - anchor.bottom - 14;
      const above = anchor.top - 14;
      const up = below < 240 && above > below;
      const width = Math.min(innerWidth - 16, Math.max(290, boxRef.current?.clientWidth ?? 0));
      Object.assign(list.current.style, {
        left: `${Math.max(8, Math.min(anchor.left - 20, innerWidth - width - 8))}px`,
        top: up ? "auto" : `${anchor.bottom + 8}px`,
        bottom: up ? `${innerHeight - anchor.top + 8}px` : "auto",
        maxHeight: `${Math.min(340, up ? above : below)}px`,
        width: `${width}px`,
      });
    };
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [open, disabled]);
  useEffect(() => {
    list.current?.querySelectorAll<HTMLElement>('[role="option"]')[active]?.scrollIntoView({ block: "nearest" });
  }, [active, open]);
  const options = useMemo(() => filterCharacters(chars, query, recent), [chars, query, recent]);
  const trimmed = query.trim();
  const hasExact = chars.some((c) => c.name === trimmed || c.display_name === trimmed);
  const showCreate = allowCreate && trimmed.length > 0 && !hasExact;
  const totalOptions = options.length + (showCreate ? 1 : 0);

  const commit = (name: string) => {
    onChange?.(name);
    onPick?.(name);
    setRecent(touchRecentChar(name));
    setQuery(name);
    setOpen(false);
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setOpen(true);
      setActive((a) => Math.min(a + 1, Math.max(0, totalOptions - 1)));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActive((a) => Math.max(a - 1, 0));
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (!open) {
        setOpen(true);
        return;
      }
      if (active < options.length) {
        commit(options[active].name);
      } else if (showCreate) {
        commit(trimmed);
      } else if (options[0]) {
        commit(options[0].name);
      }
    } else if (e.key === "Escape") {
      if (open) {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        setQuery(value ?? "");
      }
    }
  };

  return (
    <div
      ref={boxRef}
      className={`relative ${className}`}
      data-char-picker="true"
    >
      <div className="flex items-center gap-1.5 rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1 focus-within:border-[var(--accent)]">
        {value ? <CharacterAvatar name={value} hash={chars.find((c) => c.name === value)?.cover_hash} />
          : <Search size={12} className="shrink-0 text-[var(--text-faint)]" />}
        <input
          id={inputId}
          ref={inputRef}
          aria-label={ariaLabel}
          value={query}
          autoFocus={autoFocus}
          disabled={disabled}
          placeholder={placeholder}
          onFocus={(e) => {
            setOpen(true);
            setRecent(loadRecentChars());
            e.currentTarget.select();
          }}
          onChange={(e) => {
            setQuery(e.target.value);
            setActive(0);
            setOpen(true);
          }}
          onKeyDown={onKeyDown}
          className="min-w-0 flex-1 bg-transparent text-xs text-[var(--text)] outline-none placeholder:text-[var(--text-faint)] disabled:opacity-50"
        />
      </div>
      {open && !disabled && (
        <div
          ref={list}
          role="listbox"
          aria-label={ariaLabel}
          className="fixed z-[80] overflow-auto rounded-lg border border-[var(--border)] bg-[var(--bg-panel)] p-1 shadow-[var(--shadow)]"
        >
          {options.length === 0 && !showCreate && (
            <div className="px-2 py-2 text-xs text-[var(--text-faint)]">
              {query.trim() ? "没有匹配的人物" : "暂无人物，直接输入名称可新建"}
            </div>
          )}
          {options.map((c, i) => {
            const isRecent = recent.includes(c.name);
            const selected = value === c.name;
            return (
              <button
                key={c.name}
                type="button"
                role="option"
                aria-selected={selected}
                data-char-option={c.name}
                onMouseEnter={() => setActive(i)}
                onClick={() => commit(c.name)}
                className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs ${
                  i === active ? "bg-[var(--bg-hover)]" : ""
                } ${selected ? "text-[var(--accent)]" : "text-[var(--text)]"}`}
              >
                <CharacterAvatar name={c.name} hash={c.cover_hash} />
                <span className="min-w-0 flex-1 truncate" title={displayName(c.name)}>
                  {displayName(c.name)}
                  {c.display_name && c.display_name !== c.name && (
                    <span className="ml-1 text-[10px] text-[var(--text-faint)]">
                      {c.name}
                    </span>
                  )}
                </span>
                {isRecent && (
                  <span className="shrink-0 rounded bg-[var(--accent-soft)] px-1 text-[10px] text-[var(--accent)]">
                    最近
                  </span>
                )}
                <span className="shrink-0 text-[10px] text-[var(--text-faint)]">
                  {fmtCount(c.count ?? 0)} 张
                </span>
              </button>
            );
          })}
          {showCreate && (
            <button
              type="button"
              role="option"
              aria-selected={false}
              data-char-option={`__new__${trimmed}`}
              onMouseEnter={() => setActive(options.length)}
              onClick={() => commit(trimmed)}
              className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-[var(--accent)] ${
                active === options.length ? "bg-[var(--bg-hover)]" : ""
              }`}
            >
              <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded bg-[var(--accent-soft)]">
                <Plus size={13} />
              </span>
              <span className="truncate">新建人物「{trimmed}」</span>
            </button>
          )}
          {options.length > 0 && (
            <div className="border-t border-[var(--border)] px-2 pb-1 pt-1.5 text-[10px] text-[var(--text-faint)]">
              ↑↓ 选择 · Enter 确认 · 支持拼音 / 首字母 · 最近使用置顶
            </div>
          )}
        </div>
      )}
    </div>
  );
}
