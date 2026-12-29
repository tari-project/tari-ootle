-- An output with no spend key is spendable only through conditions the wallet cannot see, so no account can claim it.
UPDATE stealth_outputs
SET status = 'Invalid'
WHERE spend_key IS NULL
  AND status = 'Unspent';
