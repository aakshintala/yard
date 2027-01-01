-- A masked rent approval created this phantom row, but never sent a make.
-- Keep any row that may correspond to a real or in-flight machine.
UPDATE rented_machines
SET gone = 1, wanted = 'deleted', why = 'masked host question; no machine was made'
WHERE host = '[host]' AND gone = 0 AND service_id IS NULL
  AND NOT EXISTS (SELECT 1 FROM machine_ops WHERE machine = rented_machines.id AND operation = 'make');
