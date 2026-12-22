-- First model response of a fresh role activation; older rows remain unknown.
ALTER TABLE activations ADD COLUMN call1_input INTEGER;
ALTER TABLE activations ADD COLUMN call1_cache_write INTEGER;
ALTER TABLE activations ADD COLUMN call1_cache_read INTEGER;
