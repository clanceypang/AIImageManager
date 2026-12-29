-- Migration 012 · Cached perceptual hash per asset (R5)
-- NULL = not computed yet; computed lazily on the first near-duplicate run.

ALTER TABLE assets ADD COLUMN p_hash INTEGER;
