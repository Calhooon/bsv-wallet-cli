-- How many failed payments of a store the first passes after an upgrade would
-- hold under REFUSED_PAYMENT_COINS=hold, at most (#746). Read it on a COPY of the
-- store. It needs the wallet library's tables tx_inputs and locked_input_checks:
-- where the store is from before them, run any command of this version on the
-- copy first. `src/tracker_words_witnesses/cleanup_beaten/upgraded.rs` holds it to
-- the wallet's own rule. At most: a payment that every broadcaster refused, that
-- one took, or that has a hold already is counted too, and is not held.
WITH RECURSIVE
  -- The failed payments that lock a coin the re-check could free.
  locks(txid) AS (
    SELECT DISTINCT t.txid FROM transactions t
      JOIN outputs o ON o.spent_by = t.transaction_id AND o.spendable = 0
      JOIN transactions s ON s.transaction_id = o.transaction_id AND s.status <> 'failed'
      LEFT JOIN locked_input_checks c ON c.output_id = o.output_id
     WHERE t.status = 'failed' AND t.txid IS NOT NULL
       AND COALESCE(c.last_verdict, '') NOT IN ('spent-proven', 'beside-unreadable')),
  -- Those and what is built on them, at any distance.
  above(txid) AS (
    SELECT txid FROM locks
    UNION
    SELECT i.txid FROM above a JOIN tx_inputs i ON i.source_txid = a.txid),
  -- The failed ones that were posted, or beaten.
  posted(txid) AS (
    SELECT DISTINCT a.txid FROM above a
      JOIN transactions t ON t.txid = a.txid AND t.status = 'failed'
      JOIN proven_tx_reqs r ON r.txid = a.txid
     WHERE r.status = 'doubleSpend' OR r.history LIKE '%"processActionPost"%'
        OR r.history LIKE '%"sendWaitingHint"%' OR r.history LIKE '%"posts"%'),
  -- Each with the failed payments it is built on.
  line(txid, below) AS (
    SELECT txid, txid FROM posted
    UNION
    SELECT l.txid, p.txid FROM line l
      JOIN tx_inputs i ON i.txid = l.below
      JOIN transactions p ON p.txid = i.source_txid AND p.status = 'failed'),
  -- Dead: a mined payment of ours spends a coin of the line, or a payment it is
  -- built on gave back every coin it spent.
  dead(txid) AS (
    SELECT l.txid FROM line l
      JOIN tx_inputs i ON i.txid = l.below
      JOIN tx_inputs j ON j.source_txid = i.source_txid
        AND j.source_vout = i.source_vout AND j.txid <> i.txid
      JOIN transactions t ON t.txid = j.txid AND t.status = 'completed'
    UNION
    SELECT l.txid FROM line l WHERE l.below <> l.txid
      AND EXISTS (SELECT 1 FROM tx_inputs i
        JOIN transactions s ON s.txid = i.source_txid AND s.status <> 'failed'
        JOIN outputs o ON o.transaction_id = s.transaction_id AND o.vout = i.source_vout
        WHERE i.txid = l.below)
      AND NOT EXISTS (SELECT 1 FROM tx_inputs i
        JOIN transactions s ON s.txid = i.source_txid AND s.status <> 'failed'
        JOIN outputs o ON o.transaction_id = s.transaction_id AND o.vout = i.source_vout
        JOIN transactions b ON b.txid = i.txid
        WHERE i.txid = l.below AND o.spendable = 0
          AND (o.spent_by IS NULL OR o.spent_by = b.transaction_id)))
SELECT COUNT(*) FROM (
  SELECT txid FROM posted WHERE txid NOT IN (SELECT txid FROM dead)
  UNION
  -- A beaten payment that one still standing is built on, and waits for.
  SELECT t.txid FROM transactions t
    JOIN proven_tx_reqs r ON r.txid = t.txid AND r.status = 'doubleSpend'
    JOIN tx_inputs i ON i.source_txid = t.txid
    JOIN transactions c ON c.txid = i.txid AND c.status NOT IN ('failed', 'completed')
   WHERE t.status = 'failed');
