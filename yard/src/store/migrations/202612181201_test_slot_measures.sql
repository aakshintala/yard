-- t-874: what a split check's test slot measured (ci-throughput.md section 7,
-- measure 7): the peak memory of its test job and the size of its checkout.
ALTER TABLE builds ADD COLUMN test_peak_mem_mb INTEGER;
ALTER TABLE builds ADD COLUMN test_disk_mb INTEGER;
