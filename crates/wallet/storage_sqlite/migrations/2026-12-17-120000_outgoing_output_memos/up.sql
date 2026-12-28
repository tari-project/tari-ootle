-- Memos recorded for outgoing stealth outputs created by this wallet, linked to their lock until
-- the lock is attached to a transaction and preserved on the transaction after finalization.
CREATE TABLE outgoing_output_memos
(
    id               INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    lock_id          INTEGER                           NULL REFERENCES locks (id) ON DELETE SET NULL,
    transaction_id   TEXT                              NULL,
    resource_address TEXT                              NOT NULL,
    commitment       TEXT                              NOT NULL,
    memo_json        TEXT                              NOT NULL,
    created_at       DATETIME                          NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX outgoing_output_memos_lock_id ON outgoing_output_memos (lock_id) WHERE lock_id IS NOT NULL;
CREATE INDEX outgoing_output_memos_transaction_id ON outgoing_output_memos (transaction_id) WHERE transaction_id IS NOT NULL;
