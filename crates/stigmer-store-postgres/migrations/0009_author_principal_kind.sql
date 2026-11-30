ALTER TABLE messages ADD COLUMN author_principal_kind text COLLATE "C"
    CHECK (author_principal_kind IN ('human', 'agent', 'bridge'));
UPDATE messages m SET author_principal_kind = p.kind
  FROM principals p
 WHERE m.author_kind = 'principal' AND p.board_id = m.board_id AND p.name = m.author;
