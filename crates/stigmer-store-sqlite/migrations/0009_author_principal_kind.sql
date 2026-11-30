ALTER TABLE messages ADD COLUMN author_principal_kind TEXT
        CHECK (author_principal_kind IN ('human', 'agent', 'bridge'));
    UPDATE messages SET author_principal_kind = (
        SELECT p.kind FROM principals p
         WHERE p.board_id = messages.board_id AND p.name = messages.author)
     WHERE author_kind = 'principal';
