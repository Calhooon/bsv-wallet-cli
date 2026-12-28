-- How many failed payments of a store will wait for a person or for the network,
-- where a road of this version would end or free something of theirs, under
-- REFUSED_PAYMENT_COINS=hold (#746). Run it on a COPY of the store that a command
-- of this version has opened once: it needs the wallet library's tables tx_inputs
-- and broadcast_seen, and makes the three of the wallet's own that it reads where
-- a store has none. At most: one that every broadcaster refused is counted and is let
-- go, and one that a broadcaster took is counted and waits for the network with no
-- hold. `src/tracker_words_witnesses/cleanup_beaten/upgraded/count.rs` runs this file
-- beside every road.
CREATE TABLE IF NOT EXISTS refusal_holds (txid TEXT PRIMARY KEY, opened_at INTEGER NOT NULL, road TEXT NOT NULL, reason TEXT NOT NULL, held_inputs INTEGER NOT NULL, held_satoshis INTEGER NOT NULL, ended_at INTEGER, ended_by TEXT, CHECK (ended_by IS NULL OR ended_by IN ('proof','competitor','operator')));
CREATE TABLE IF NOT EXISTS refusal_hold_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS tracker_states (txid TEXT PRIMARY KEY, built INTEGER NOT NULL DEFAULT 1, hints TEXT NOT NULL DEFAULT '[]', bump TEXT, word TEXT NOT NULL DEFAULT 'unknown', height INTEGER, header_hash TEXT, reask TEXT, asks INTEGER NOT NULL DEFAULT 0, next_ask_at INTEGER, reannounce_beef BLOB, reannounce_at INTEGER, on_accept TEXT, updated_at INTEGER NOT NULL DEFAULT 0, chain TEXT NOT NULL DEFAULT '[]', verdict TEXT, follow_up TEXT);
WITH RECURSIVE
  -- What each payment spends, by its bytes or by the coin's own row.
  spends(txid, source, vout) AS MATERIALIZED (
    SELECT txid, source_txid, source_vout FROM tx_inputs
    UNION
    SELECT t.txid, s.txid, o.vout FROM outputs o
      JOIN transactions t ON t.transaction_id = o.spent_by
      JOIN transactions s ON s.transaction_id = o.transaction_id),
  live(txid) AS MATERIALIZED (
    SELECT txid FROM transactions WHERE txid IS NOT NULL AND status NOT IN ('failed', 'completed')),
  -- The coins of ours that a failed payment did not make, and who has each.
  coins(txid, vout, on_offer, by) AS MATERIALIZED (
    SELECT s.txid, o.vout, o.spendable, t.txid FROM outputs o
      JOIN transactions s ON s.transaction_id = o.transaction_id AND s.status <> 'failed'
      LEFT JOIN transactions t ON t.transaction_id = o.spent_by
      LEFT JOIN locked_input_checks c ON c.output_id = o.output_id
     WHERE (o.basket_id IS NOT NULL OR o.spent_by IS NOT NULL)
       AND COALESCE(c.last_verdict, '') <> 'spent-proven'),
  -- What a road may end, or free a coin of: a live payment; a failed one that locks
  -- a coin, or whose coin is off with nobody's name on it; a failed one under a
  -- live one.
  ends(txid) AS (
    SELECT txid FROM live
    UNION
    SELECT f.txid FROM transactions f JOIN spends i ON i.txid = f.txid
      JOIN coins o ON o.txid = i.source AND o.vout = i.vout
     WHERE f.status = 'failed' AND o.on_offer = 0 AND COALESCE(o.by, f.txid) = f.txid
    UNION
    SELECT f.txid FROM transactions f JOIN spends i ON i.source = f.txid
      JOIN live l ON l.txid = i.txid WHERE f.status = 'failed'),
  -- Whom it asks: those, what is built on them, and the failed ones that spend a
  -- coin of theirs too.
  asked(txid) AS (
    SELECT txid FROM ends
    UNION
    SELECT i.txid FROM asked a JOIN spends i ON i.source = a.txid
    UNION
    SELECT f.txid FROM asked a JOIN spends i ON i.txid = a.txid
      JOIN spends j ON j.source = i.source AND j.vout = i.vout
      JOIN transactions f ON f.txid = j.txid AND f.status = 'failed'),
  -- The failed ones of them that were posted, or beaten, or whose request the wallet
  -- library purged a month after they failed: nobody knows what those were answered.
  posted(txid) AS (
    SELECT a.txid FROM asked a
      JOIN transactions t ON t.txid = a.txid AND t.status = 'failed'
      LEFT JOIN proven_tx_reqs r ON r.txid = a.txid
     WHERE r.txid IS NULL AND COALESCE(julianday(t.created_at), 0) < julianday('now') - 29 OR r.status = 'doubleSpend' OR r.history LIKE '%"posts"%'
        OR r.history LIKE '%"processActionPost"%' OR r.history LIKE '%"sendWaitingHint"%'
        OR r.history LIKE '%"immediateBroadcastHint"%' OR r.history LIKE '%"lostProofAnnounce"%'
        OR r.history LIKE '%"broadcasterRefusalHint"%'),
  -- Each with the failed payments it is built on, and each live one with its own.
  line(txid, below) AS (
    SELECT txid, txid FROM posted
    UNION
    SELECT txid, txid FROM live
    UNION
    SELECT l.txid, p.txid FROM line l JOIN spends i ON i.txid = l.below
      JOIN transactions p ON p.txid = i.source AND p.status = 'failed'),
  -- Of those, each that spent a coin of ours and keeps none, with what is built on it.
  back(txid, above) AS (
    SELECT DISTINCT l.below, l.below FROM line l WHERE l.below <> l.txid
      AND EXISTS (SELECT 1 FROM spends i JOIN coins o ON o.txid = i.source AND o.vout = i.vout
        WHERE i.txid = l.below)
      AND NOT EXISTS (SELECT 1 FROM spends i JOIN coins o ON o.txid = i.source AND o.vout = i.vout
        WHERE i.txid = l.below AND o.on_offer = 0 AND COALESCE(o.by, l.below) = l.below)
    UNION
    SELECT b.txid, i.txid FROM back b JOIN spends i ON i.source = b.above),
  -- Where somebody has, or may have, one of the line, that line is not over.
  had(txid) AS MATERIALIZED (
    SELECT txid FROM live
    UNION SELECT t.txid FROM transactions t LEFT JOIN proven_tx_reqs r ON r.txid = t.txid
     WHERE t.status = 'failed' AND r.txid IS NULL
       AND COALESCE(julianday(t.created_at), 0) < julianday('now') - 29
    UNION SELECT txid FROM refusal_holds WHERE ended_at IS NULL
    UNION SELECT txid FROM broadcast_seen WHERE status <> 'rejected'
    UNION SELECT txid FROM proven_txs
    UNION SELECT substr(key, 7) FROM refusal_hold_meta WHERE key LIKE 'taken:%'
    UNION SELECT txid FROM tracker_states WHERE word IN ('handed', 'announced', 'seen', 'mined', 'stale')
      OR hints LIKE '%ccepted%' OR hints LIKE '%een%' OR hints LIKE '%ined%'
      OR hints LIKE '%resent%'
    UNION SELECT txid FROM proven_tx_reqs WHERE status NOT IN ('invalid', 'failed')
      OR history LIKE '%"success"%' OR history LIKE '%"accepted"%' OR history LIKE '%oubleSpend%'
      OR history LIKE '%"orphanMempool":true%' OR history LIKE '%"outcome":"orphanMempool"%'),
  -- Never mined: a mined payment of ours spends a coin of the line, or the line is over.
  dead(txid) AS (
    SELECT l.txid FROM line l JOIN spends i ON i.txid = l.below
      JOIN spends j ON j.source = i.source AND j.vout = i.vout AND j.txid <> i.txid
      JOIN transactions t ON t.txid = j.txid AND t.status = 'completed'
    UNION
    SELECT l.txid FROM line l JOIN back b ON b.txid = l.below AND l.below <> l.txid
     WHERE NOT EXISTS (SELECT 1 FROM back o JOIN had h ON h.txid = o.above WHERE o.txid = b.txid))
SELECT COUNT(*) FROM (
  SELECT txid FROM posted WHERE txid NOT IN (SELECT txid FROM dead)
  UNION
  -- One that is held already.
  SELECT h.txid FROM refusal_holds h
    JOIN transactions t ON t.txid = h.txid AND t.status = 'failed' WHERE h.ended_at IS NULL
  UNION
  -- A beaten payment under one that is not over, which waits for what beat it: by
  -- its request, or, once that was purged or given up, by the row the first open wrote.
  SELECT l.below FROM line l
    LEFT JOIN proven_tx_reqs r ON r.txid = l.below
    LEFT JOIN refusal_holds h ON h.txid = l.below
   WHERE l.txid <> l.below
     AND (r.status = 'doubleSpend' OR h.ended_by = 'competitor' AND h.reason IN
       ('beaten under an earlier version: left as it was',
        'beaten, and neither it nor what is built on it spent a coin of this wallet or left it unspent change'))
     AND (l.txid IN (SELECT txid FROM live) OR l.txid NOT IN (SELECT txid FROM dead)));
