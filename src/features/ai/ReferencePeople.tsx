import { useEffect, useMemo, useRef, useState } from "react";
import { UserRound } from "lucide-react";
import type { ReferencePerson, ReferenceStatus } from "@/lib/ipc";
import CoverImage from "@/components/CoverImage";
import { fmtCount } from "@/lib/format";
import { pinyinIndex } from "@/lib/charSearch";
import "./reference-people.css";

const PAGE_SIZE = 24;
const filters = ["全部人物", "有参照", "无有效参照", "有跳过", "超出抽样上限", "样本有变动"];

function reason(row: ReferencePerson, info: ReferenceStatus) {
  const s = row.snapshot;
  if (!s) {
    if (info.details_available) return "新增 · 尚未抽样";
    if (info.action === "build") return "尚未构建";
    return "用图数待核实";
  }
  const parts = [];
  if (!row.library) parts.push("仅旧参照中有");
  else if (!row.same_sample) parts.push("样本已变");
  if (!s.used) parts.push("无有效参照");
  if (s.skipped) {
    if (s.failed == null) parts.push("未检出人脸或读取失败");
    else {
      if (s.skipped > s.failed) parts.push(`未检出人脸 ${fmtCount(s.skipped - s.failed)}`);
      if (s.failed) parts.push(`读取失败 ${fmtCount(s.failed)}`);
    }
  }
  if (row.same_sample && row.library > (info.sample_limit ?? 24)) parts.push("达到抽样上限");
  return parts.join(" · ") || "已纳入全部图片";
}

function matches(row: ReferencePerson, filter: string, limit: number) {
  switch (filter) {
    case "有参照": return !!row.snapshot?.used;
    case "无有效参照": return row.snapshot?.used === 0;
    case "有跳过": return !!row.snapshot?.skipped;
    case "超出抽样上限": return row.library > limit;
    case "样本有变动": return row.same_sample === false;
    default: return true;
  }
}

function images(n?: number | null) {
  return n == null ? "—" : `${fmtCount(n)} 张`;
}

function Cover({ hash, name }: { hash?: string | null; name: string }) {
  const [broken, setBroken] = useState(false);
  return (
    <span className="ref-cover">
      {hash && !broken ? (
        <CoverImage
          name={name}
          hash={hash}
          shape="square"
          className="h-full w-full"
          loading="lazy"
          decoding="async"
          alt=""
          onError={() => setBroken(true)}
        />
      ) : <UserRound role="img" aria-label="暂无封面" size={42} strokeWidth={1.25} />}
    </span>
  );
}

function Diagnostics({ row, info, onClose }: {
  row: ReferencePerson;
  info: ReferenceStatus;
  onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => { dialog.current?.showModal(); }, []);
  const s = row.snapshot;
  const limit = info.sample_limit ?? 24;
  const comparable = row.same_sample && s && s.skipped != null &&
    s.used + s.skipped === Math.min(row.library, limit) ? s : null;
  return (
    <dialog ref={dialog} role="dialog" aria-modal="true" aria-labelledby="ref-detail-name"
      onClose={onClose} className="ref-diagnostics">
      <h4 className="font-semibold" id="ref-detail-name">{row.name}</h4>
      <p className="my-2 text-[var(--text-muted)]">{reason(row, info)}</p>
      <dl>
        <dt>当前图库</dt><dd>{images(row.library)}</dd>
        <dt>生效用图</dt><dd>{images(s?.used)}</dd>
        <dt>未纳入</dt><dd>{images(comparable ? row.library - comparable.used : null)}</dd>
        <dt>未抽样</dt><dd>{images(comparable ? Math.max(0, row.library - limit) : null)}</dd>
        <dt>构建跳过</dt><dd>{images(s?.skipped)}</dd>
      </dl>
      <p className="my-3 text-xs text-[var(--text-muted)]">
        每人最多抽取 {limit} 张。未纳入 = 未抽样 + 构建跳过。{!comparable && "无法核对的数字显示为「—」。"}
      </p>
      <form method="dialog" className="text-right"><button>关闭</button></form>
    </dialog>
  );
}

export function ReferencePeople({ info }: { info: ReferenceStatus }) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState(filters[0]);
  const [page, setPage] = useState(0);
  const [selected, setSelected] = useState<ReferencePerson | null>(null);
  const limit = info.sample_limit ?? 24;
  const index = useMemo(() => (info.people ?? []).map((row) => {
    const { full, initials } = pinyinIndex(row.name);
    return { row, key: [row.name.toLowerCase().replace(/\s+/g, ""), full, initials].join("\n") };
  }), [info.people]);
  const rows = useMemo(() => {
    const q = query.toLowerCase().replace(/\s+/g, "");
    return index.filter(({ row, key }) => key.includes(q) && matches(row, filter, limit));
  }, [index, query, filter, limit]);
  const pages = Math.max(1, Math.ceil(rows.length / PAGE_SIZE));
  const current = Math.min(page, pages - 1);
  const start = current * PAGE_SIZE;
  const pager = pages > 1 && <>
    <button disabled={current === 0} onClick={() => setPage(current - 1)}>上一页</button>
    <button disabled={current + 1 >= pages} onClick={() => setPage(current + 1)}>下一页</button>
  </>;

  return (
    <section id="ref-people" className="ref-people mt-4 rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4" aria-label="逐人明细" data-ref-people>
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="mr-auto font-semibold">逐人明细</h3>
        <input type="search" aria-label="搜索人物" placeholder="姓名、拼音或首字母" value={query} autoComplete="off" spellCheck={false}
          onChange={(e) => { setQuery(e.target.value); setPage(0); }} />
        <select aria-label="筛选参照状态" value={filter} onChange={(e) => { setFilter(e.target.value); setPage(0); }}>
          {filters.map((f) => <option key={f}>{f}</option>)}
        </select>
      </div>
      {!info.details_available && (
        <p className="mt-1 text-xs leading-relaxed text-[var(--text-muted)]">
          {info.action === "build" ? "构建后可查看实际用图和跳过情况。"
            : info.reference_format === "legacy" ? "旧版清单没有可核对的逐人记录，暂列当前图库。下次更新后可查看明细。"
            : info.usable ? "暂时无法核实逐人记录，仅列当前图库。请检查本地 AI 组件后重新检查。"
            : "当前没有可用参照，仅显示当前图库。"}
        </p>
      )}
      {info.state === "stale" && info.usable && info.details_available && (
        <p className="mt-1 text-xs text-[var(--warning)]">仍在使用旧参照。生效用图取自上次构建，无法核对时显示「—」。</p>
      )}
      <div className="my-2 flex flex-wrap items-center gap-2 text-xs">
        <span role="status" className="mr-auto">共 {fmtCount(rows.length)} 人{pages > 1 && ` · 第 ${current + 1} / ${pages} 页`}</span>
        {pager}
      </div>
      {rows.length ? (
        <ul className="ref-grid tabular-nums">
          {rows.slice(start, start + PAGE_SIZE).map(({ row }) => (
            <li key={row.name}>
              <button type="button" className="ref-person" aria-haspopup="dialog" data-ref-person
                onClick={() => setSelected(row)} title={`${row.name} · 查看用图详情`}>
                <Cover key={row.cover_hash} hash={row.cover_hash} name={row.name} />
                <strong>{row.name}</strong>
                <span className="ref-count">当前图库 <b>{images(row.library)}</b></span>
                <span className="ref-count">生效用图 <b>{images(row.snapshot?.used)}</b></span>
              </button>
            </li>
          ))}
        </ul>
      ) : <p className="py-3 text-center text-[var(--text-muted)]">{info.people?.length ? "没有符合条件的人物" : "暂无已归类人物"}</p>}
      {selected && <Diagnostics row={selected} info={info} onClose={() => setSelected(null)} />}
    </section>
  );
}
