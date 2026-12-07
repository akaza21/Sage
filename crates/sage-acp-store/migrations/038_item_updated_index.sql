-- Chat search re-indexes primary text edited after its watermark; this index
-- lets that pass seek the edited range instead of reading every item row.
CREATE INDEX idx_items_project_updated
  ON items(project_id, updated_at);
