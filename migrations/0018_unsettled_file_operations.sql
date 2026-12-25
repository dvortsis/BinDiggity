-- Every start finishes or abandons the publications that a crash interrupted. There is one row
-- for each download ever made, and almost all of them are done.
CREATE INDEX idx_filesystem_operations_unsettled ON filesystem_operations(op_id)
    WHERE state IN ('staging', 'publishing');
