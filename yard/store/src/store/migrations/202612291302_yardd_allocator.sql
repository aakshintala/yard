-- Allocator accounting is diagnostic; it does not change the memory limits.
-- NULL on old samples and on platforms without glibc.
ALTER TABLE yardd_samples ADD COLUMN allocator TEXT;
