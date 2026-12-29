#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Conservative face grouping for the AI sidecar (docs/13 §5).

Why this module exists
----------------------
The original `cluster` command runs HDBSCAN with `min_cluster_size` only. On
the baseline sample (findings.md, 2026-12-22) that put unrelated people into
the same group (3/3 and 12/18 mixed groups). HDBSCAN also has no notion of a
"minimum pairwise similarity", so a single bridge image can chain two
different people together.

This module groups faces with an explicit *complete-linkage* rule: every pair
of images inside a group must have cosine similarity >= `min_similarity`.
Groups are also capped at `max_group_size` (default 12) so each card stays
reviewable in one pass; remaining candidates are left for later seeds. Images
that cannot join such a tight group are returned as `doubtful` instead of
being forced into a mixed group. Original `cluster` behaviour is untouched;
callers opt in explicitly (payload `mode: "conservative"`).

Memory and time
---------------
`conservative_cluster` never materialises an n x n similarity matrix. It keeps
the L2-normalised embeddings (n x d float32), an assignment vector, one
similarity block of at most `block_rows x n` float32 (bounded by
`max_block_bytes`, default 32 MiB), and an O(n) per-seed candidate array. For
a full unnamed library of ~7,000 faces that is roughly 14 MiB embeddings +
14-32 MiB working block, independent of n^2. Each added group member costs one
matrix-vector product (bounded by max_group_size), so dense all-similar inputs
split into capped groups without quadratic candidate copying.

Public API
----------
    conservative_cluster(
        ids, embeddings, *, min_similarity=0.70, min_size=2,
        max_group_size=12, block_rows=512,
        max_block_bytes=32 * 1024 * 1024,
    ) -> dict

`ids` and rows of `embeddings` are aligned 1:1. Embeddings are expected to be
512-d ArcFace vectors (the sidecar already L2-normalises them); the function
re-normalises defensively. Any row containing NaN/Inf or with zero norm is
treated as invalid as a whole (never partially sanitised) and is excluded from
grouping. Returned groups are ordered by size desc, then similarity desc, then
first id; each group's `similarity` is the minimum pairwise cosine similarity
inside the group (rounded to 4 decimals).
"""
from __future__ import annotations

import math
from typing import Sequence

import numpy as np

DEFAULT_MIN_SIMILARITY = 0.70
DEFAULT_MIN_SIZE = 2
DEFAULT_MAX_GROUP_SIZE = 12
DEFAULT_MAX_BLOCK_BYTES = 32 * 1024 * 1024


def _normalize_rows(embeddings):
    """Return (X, valid): contiguous float32 unit rows and a per-row mask.

    A row with any NaN/Inf is invalid as a whole; it is zeroed and excluded
    rather than partially sanitised into a usable vector.
    """
    X = np.asarray(embeddings, dtype=np.float32)
    if X.ndim != 2:
        if X.size == 0:
            return np.zeros((0, 0), dtype=np.float32), np.zeros(0, dtype=bool)
        raise ValueError("embeddings must be a 2-D array (n, dim)")
    n = X.shape[0]
    if n == 0:
        return X, np.zeros(0, dtype=bool)
    finite = np.isfinite(X).all(axis=1)
    X = X.copy()
    X[~finite] = 0.0
    norms = np.linalg.norm(X, axis=1)
    valid = finite & (norms > 1e-8)
    if valid.any():
        X[valid] /= norms[valid, None]
    X[~valid] = 0.0
    return np.ascontiguousarray(X, dtype=np.float32), valid


def conservative_cluster(
    ids: Sequence,
    embeddings,
    *,
    min_similarity: float = DEFAULT_MIN_SIMILARITY,
    min_size: int = DEFAULT_MIN_SIZE,
    max_group_size: int = DEFAULT_MAX_GROUP_SIZE,
    block_rows: int = 512,
    max_block_bytes: int = DEFAULT_MAX_BLOCK_BYTES,
) -> dict:
    """Group highly similar faces into tight, small (complete-linkage) groups.

    Parameters
    ----------
    ids:
        Stable item ids, aligned with the rows of `embeddings` (e.g. asset ids).
    embeddings:
        Sequence of vectors or 2-D array of shape (len(ids), dim).
    min_similarity:
        Every pair of members in a group must have cosine similarity at least
        this value. Clamped to (0, 1]; default 0.70 (same conservative bar as
        the baseline high-confidence evaluation in findings.md).
    min_size:
        Minimum group size (>= 2). Default 2 keeps the comparison with the old
        HDBSCAN `min_cluster_size=2` fair.
    max_group_size:
        Maximum members per group (default 12 so a card is reviewable in one
        pass; 0 = unlimited). Remaining candidates stay available for later
        seeds.
    block_rows / max_block_bytes:
        Working-memory cap for the similarity block; effective block rows are
        min(block_rows, max(1, max_block_bytes / (4 * n))).

    Returns
    -------
    dict with keys:
        groups:   [{items: [id, ...], size: int, similarity: float}]
        doubtful: [id, ...]  (valid faces that are not in any group)
        invalid:  [id, ...]  (non-finite / zero-norm vectors, never grouped)
        threshold: float
        min_size: int
        max_group_size: int
        total: int (number of aligned inputs)
        face_count: int (inputs with a usable finite non-zero embedding)
    """
    ids = list(ids)
    n = len(ids)
    threshold = float(min_similarity)
    if not math.isfinite(threshold) or threshold <= 0.0:
        threshold = DEFAULT_MIN_SIMILARITY
    threshold = min(threshold, 1.0)
    min_size = max(2, int(min_size))
    max_group_size = max(0, int(max_group_size))
    if n == 0:
        return {
            "groups": [],
            "doubtful": [],
            "invalid": [],
            "threshold": threshold,
            "min_size": min_size,
            "max_group_size": max_group_size,
            "total": 0,
            "face_count": 0,
        }
    X, valid = _normalize_rows(embeddings)
    if X.shape[0] != n:
        raise ValueError(
            "ids (%d) and embeddings rows (%d) must have the same length"
            % (n, X.shape[0])
        )
    if max_group_size == 1 or max_group_size < 0:
        # A 1-member cap can never satisfy min_size >= 2.
        max_group_size = 1

    assigned = ~valid  # invalid rows are never grouped
    groups = []

    bytes_per_row = max(1, 4 * n)
    if max_block_bytes > 0:
        row_cap = max(1, int(max_block_bytes) // bytes_per_row)
        eff_block = max(1, min(int(block_rows), row_cap))
    else:
        eff_block = max(1, int(block_rows))

    # Walk seeds in deterministic input order. Similarity rows are computed
    # once per block of seeds with a single matrix multiply, keeping memory
    # bounded to eff_block * n * 4 bytes.
    for block_start in range(0, n, eff_block):
        block_end = min(n, block_start + eff_block)
        if assigned[block_start:block_end].all():
            continue
        # (rows in this block, n) float32; X is unit-normalised so dot = cos.
        S = X[block_start:block_end] @ X.T
        for seed in range(block_start, block_end):
            if assigned[seed]:
                continue
            if not valid[seed]:
                assigned[seed] = True
                continue
            sims = S[seed - block_start]
            cand_mask = (~assigned) & (sims >= threshold)
            cand_mask[seed] = False
            candidates = np.nonzero(cand_mask)[0]
            if candidates.size == 0 or max_group_size == 1:
                assigned[seed] = True
                continue
            # Highest similarity to the seed first; ties by input order.
            order = np.argsort(-sims[candidates], kind="stable")
            ordered = candidates[order]
            # min_sim[k] = minimum similarity of ordered[k] to the group so
            # far. Updated incrementally with one mat-vec per added member.
            min_sim = sims[ordered].astype(np.float32, copy=True)
            group = [int(seed)]
            group_min = 1.0
            for k in range(ordered.size):
                if max_group_size and len(group) >= max_group_size:
                    break
                j = int(ordered[k])
                pair_min = float(min_sim[k])
                if pair_min < threshold:
                    continue
                group.append(j)
                group_min = min(group_min, pair_min)
                if max_group_size and len(group) >= max_group_size:
                    break
                # Only candidates still later in the order can be added; they
                # are already represented in ordered[k + 1:].
                sj = X @ X[j]
                min_sim[k + 1:] = np.minimum(min_sim[k + 1:], sj[ordered[k + 1:]])
            if len(group) >= min_size:
                assigned[group] = True
                groups.append(
                    {
                        "items": [ids[i] for i in group],
                        "size": len(group),
                        "similarity": round(group_min, 4),
                    }
                )
            else:
                # Seed stays doubtful; its candidates remain available so they
                # can still form a tight group with a later seed.
                assigned[seed] = True

    groups.sort(
        key=lambda g: (
            -int(g["size"]),
            -float(g["similarity"]),
            str(g["items"][0]) if g["items"] else "",
        )
    )
    grouped = set()
    for g in groups:
        grouped.update(g["items"])
    doubtful = [ids[i] for i in range(n) if valid[i] and ids[i] not in grouped]
    invalid = [ids[i] for i in range(n) if not valid[i]]
    return {
        "groups": groups,
        "doubtful": doubtful,
        "invalid": invalid,
        "threshold": threshold,
        "min_size": min_size,
        "max_group_size": max_group_size,
        "total": n,
        "face_count": int(valid.sum()),
    }


def conservative_update(
    ids: Sequence,
    embeddings,
    new_ids: Sequence,
    previous_groups: Sequence = (),
    previous_doubtful: Sequence = (),
    *,
    min_similarity: float = DEFAULT_MIN_SIMILARITY,
    min_size: int = DEFAULT_MIN_SIZE,
    max_group_size: int = DEFAULT_MAX_GROUP_SIZE,
) -> dict:
    """Incremental conservative grouping across batches (docs/13 §5).

    `ids`/`embeddings` cover every face vector relevant to this update:
    previous group members + previous doubtful faces + the new batch (all
    aligned 1:1). `new_ids` are the items from the new batch; only they act as
    new seeds. `previous_groups` keeps the previous complete-linkage groups
    (each `{"items": [...], "similarity": ...}` or a plain id list).

    Steps:
      1. new items attach to an existing group when their minimum cosine
         similarity to ALL current members is >= `min_similarity` (best group
         wins; capped by `max_group_size`), so the same person can meet across
         batches without recomputing the whole library;
      2. remaining new items seed complete-linkage groups over themselves plus
         the previous doubtful faces (previous doubtful faces are never
         re-seeded, so their cost is O(new * doubtful), not O(doubtful^2));
      3. previous groups stay as-is otherwise; ungrouped valid faces are
         returned as `doubtful`.

    Memory stays bounded: O(n*d) for the passed vectors plus O(n) per-seed
    arrays; no n x n similarity matrix is built.
    """
    ids = list(ids)
    n = len(ids)
    threshold = float(min_similarity)
    if not math.isfinite(threshold) or threshold <= 0.0:
        threshold = DEFAULT_MIN_SIMILARITY
    threshold = min(threshold, 1.0)
    min_size = max(2, int(min_size))
    max_group_size = max(0, int(max_group_size))
    if n == 0:
        return {
            "groups": [],
            "doubtful": [],
            "invalid": [],
            "threshold": threshold,
            "min_size": min_size,
            "max_group_size": max_group_size,
            "total": 0,
            "face_count": 0,
        }
    X, valid = _normalize_rows(embeddings)
    if X.shape[0] != n:
        raise ValueError(
            "ids (%d) and embeddings rows (%d) must have the same length"
            % (n, X.shape[0])
        )
    idx_of = {}
    for i, iid in enumerate(ids):
        if iid not in idx_of:
            idx_of[iid] = i

    def group_min_sim(member_ids):
        idxs = [idx_of[m] for m in member_ids]
        if len(idxs) < 2:
            return 1.0
        M = X[idxs]
        S = M @ M.T
        return float(S[~np.eye(len(idxs), dtype=bool)].min())

    groups = []
    group_indices = []
    in_group = set()
    # 1) keep previous groups (filtered to valid ids in this update).
    for g in previous_groups or ():
        raw = g.get("items") if isinstance(g, dict) else g
        kept = []
        seen = set()
        for iid in raw or ():
            if iid in seen or iid in in_group:
                continue
            seen.add(iid)
            pos = idx_of.get(iid)
            if pos is None or not valid[pos]:
                continue
            kept.append(iid)
        if len(kept) >= min_size:
            sim = group_min_sim(kept)
            groups.append(
                {
                    "items": kept,
                    "size": len(kept),
                    "similarity": round(sim, 4),
                }
            )
            group_indices.append([idx_of[m] for m in kept])
            in_group.update(kept)

    # 2) new batch order (dedup, valid, not already in a previous group).
    new_order = []
    seen_new = set()
    for iid in new_ids:
        if iid in seen_new:
            continue
        seen_new.add(iid)
        pos = idx_of.get(iid)
        if pos is None or not valid[pos] or iid in in_group:
            continue
        new_order.append(iid)

    # 3) attach new items to existing groups when compatible with every member.
    remaining_new = []
    for iid in new_order:
        i = idx_of[iid]
        best_gi = None
        best_mn = -1.0
        if max_group_size != 1:
            for gi, g in enumerate(groups):
                if max_group_size and len(g["items"]) >= max_group_size:
                    continue
                mn = float((X[group_indices[gi]] @ X[i]).min())
                if mn >= threshold and mn > best_mn:
                    best_mn = mn
                    best_gi = gi
        if best_gi is not None:
            groups[best_gi]["items"].append(iid)
            group_indices[best_gi].append(i)
            groups[best_gi]["size"] = len(groups[best_gi]["items"])
            groups[best_gi]["similarity"] = round(
                min(float(groups[best_gi]["similarity"]), best_mn), 4
            )
            in_group.add(iid)
        else:
            remaining_new.append(iid)

    # 4) residual: previous doubtful + remaining new; only new items seed.
    pool_ids = []
    pool_seen = set()
    for iid in list(previous_doubtful or ()) + remaining_new:
        if iid in pool_seen or iid in in_group:
            continue
        pool_seen.add(iid)
        pos = idx_of.get(iid)
        if pos is None or not valid[pos]:
            continue
        pool_ids.append(iid)
    if pool_ids:
        pool_pos = {iid: k for k, iid in enumerate(pool_ids)}
        pool_X = X[[idx_of[iid] for iid in pool_ids]]
        pool_assigned = np.zeros(len(pool_ids), dtype=bool)
        for seed_id in remaining_new:
            s = pool_pos.get(seed_id)
            if s is None or pool_assigned[s]:
                continue
            seed_vec = pool_X[s]
            sims = pool_X @ seed_vec
            cand_mask = (~pool_assigned) & (sims >= threshold)
            cand_mask[s] = False
            cands = np.nonzero(cand_mask)[0]
            if cands.size == 0 or max_group_size == 1:
                pool_assigned[s] = True
                continue
            order = np.argsort(-sims[cands], kind="stable")
            ordered = cands[order]
            min_sim = sims[ordered].astype(np.float32, copy=True)
            local = [int(s)]
            group_min = 1.0
            for k in range(ordered.size):
                if max_group_size and len(local) >= max_group_size:
                    break
                j = int(ordered[k])
                pair_min = float(min_sim[k])
                if pair_min < threshold:
                    continue
                local.append(j)
                group_min = min(group_min, pair_min)
                if max_group_size and len(local) >= max_group_size:
                    break
                sj = pool_X @ pool_X[j]
                min_sim[k + 1:] = np.minimum(
                    min_sim[k + 1:], sj[ordered[k + 1:]]
                )
            if len(local) >= min_size:
                pool_assigned[local] = True
                items = [pool_ids[j] for j in local]
                groups.append(
                    {
                        "items": items,
                        "size": len(items),
                        "similarity": round(group_min, 4),
                    }
                )
                in_group.update(items)
            else:
                pool_assigned[s] = True

    grouped = set()
    for g in groups:
        grouped.update(g["items"])
    doubtful = [ids[i] for i in range(n) if valid[i] and ids[i] not in grouped]
    invalid = [ids[i] for i in range(n) if not valid[i]]
    groups.sort(
        key=lambda g: (
            -int(g["size"]),
            -float(g["similarity"]),
            str(g["items"][0]) if g["items"] else "",
        )
    )
    return {
        "groups": groups,
        "doubtful": doubtful,
        "invalid": invalid,
        "threshold": threshold,
        "min_size": min_size,
        "max_group_size": max_group_size,
        "total": n,
        "face_count": int(valid.sum()),
    }
