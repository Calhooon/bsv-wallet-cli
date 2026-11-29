/**
 * E2E.36: the hold default for a refused payment's coins, end to end through
 * the command line (REFUSED_PAYMENT_COINS unset: `hold`).
 *
 * A third wallet, C (:3372), holds one coin the stub mined for it (a coinbase
 * of its own, matured by 99 empty stub blocks, so nothing of A's or the
 * funder's is in the scene's sats). C sends 1,000
 * sats to A while the stub's broadcaster refuses the next post
 * (`POST /_stub/reject`): the payment stays `sending`, its input spent by it.
 * Its row is aged past `reconcile-broadcasts`' ten-minute line in C's store.
 * The stub's broadcaster then answers its status `REJECTED`, and both voting
 * chain indexes (WhatsOnChain's and Bitails' shapes) a clean 404: the
 * definitive absence.
 *   1. `reconcile-broadcasts --execute` opens the hold: the coin is not
 *      returned; `balance` names the held line and leaves its sum out of
 *      `satoshis`; `actions --held` lists it; a `createAction` over the
 *      offered sum is the 402 with the held clause;
 *   2. `cleanup-abandoned --execute` leaves it held and says so;
 *   3. `release-held <txid>` writes nothing (the record's rows before and
 *      after) and prints the warning;
 *   4. `release-held <txid> --execute` releases on the fresh absence: exit 0,
 *      the `released:` line, the hold ended `operator`, the payment retired,
 *      the hold's line gone from `balance`; C's coin comes back on the
 *      library's retire rule alone (an explorer's clean unspent): behind the
 *      wall the toolbox's own WhatsOnChain and Bitails providers cannot look
 *      (toolbox #98), so the coin is asked again by the locked-input re-check
 *      and is never offered without that word, which the scene asserts;
 *   5. a second `release-held <txid> --execute` is refused `no_hold`, exit
 *      non-zero;
 *   6. `GET /health` names one open hold before the release and none after.
 * Hermetic alone: no real broadcaster is told to refuse. Cost: 0 sats (C's
 * coin is the stub's).
 */
const { execFileSync, spawnSync } = require('child_process');
const path = require('path');
const { startWallet, teardownWallet, parseCliJson, BSV } = require('../lib/setup');
const { ANYONE_KEY, buildP2PKH } = require('../lib/wallet-client');
const hermetic = require('../lib/hermetic');

const C_PORT = parseInt(process.env.WALLET_C_PORT || '3372');
const COIN = 6_000;
const PAY = 1_000;

/** A command in `wallet`'s directory: its exit status, stdout and stderr. */
function run(wallet, args) {
  const r = spawnSync(BSV, args, { cwd: wallet.dir, encoding: 'utf-8' });
  return { status: r.status, stdout: (r.stdout || '').trim(), stderr: (r.stderr || '').trim() };
}

/** `sqlite3` over `wallet`'s store: its output lines. */
function sql(wallet, statement) {
  return execFileSync('sqlite3', [path.join(wallet.dir, 'wallet.db'), statement], { encoding: 'utf-8' }).trim();
}

/** One call to the stub's own routes; asked once more when the socket was gone. */
async function stub(route, body, again = true) {
  try { return await stubOnce(route, body); } catch (e) {
    if (!again || !(e instanceof TypeError)) throw e;
    return stubOnce(route, body);
  }
}

async function stubOnce(route, body) {
  const resp = await fetch(`${hermetic.bases.stub}${route}`, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!resp.ok) throw new Error(`stub ${route}: ${resp.status} ${await resp.text()}`);
  return resp.json();
}

/** The hold record's rows, every column, as text (none before any hold). */
function recordRows(wallet) {
  const tables = sql(wallet, "SELECT name FROM sqlite_master WHERE type='table' AND name LIKE 'refusal_hold%' ORDER BY name");
  if (!tables) return '';
  return tables.split('\n').map(t => `${t}: ${sql(wallet, `SELECT * FROM ${t} ORDER BY 1`)}`).join('\n');
}

module.exports = {
  name: 'refusal-hold',
  description: 'a refused payment absent everywhere is held, listed, refused at the gate and released by the operator',

  async run(walletA, walletB, assert) {
    if (!hermetic.enabled) {
      console.log('       hermetic alone: the stub is told to refuse the post; no real broadcaster is');
      return { skipped: 'hermetic alone' };
    }
    const walletC = await startWallet(C_PORT, 'wallet-C');
    let keep = false;
    try {
      // C's coin: a coinbase the stub mines to C's BRC-29 address, matured.
      const key = await walletC.client.getPublicKey([2, '3241645161d8'], 'SfKxPIJNgdI= NaGLC6fMH50=', ANYONE_KEY, true);
      const minted = await stub('/fund', { script: buildP2PKH(key.publicKey), satoshis: COIN });
      for (let i = 0; i < 99; i++) await stub('/mine', { txids: [] });
      await walletC.client.internalizeAction(Array.from(Buffer.from(minted.beef, 'hex')), [{
        outputIndex: 0,
        protocol: 'wallet payment',
        paymentRemittance: { derivationPrefix: 'SfKxPIJNgdI=', derivationSuffix: 'NaGLC6fMH50=', senderIdentityKey: ANYONE_KEY },
      }], 'E2E.36 C\'s coin');
      const funding = { txid: minted.txid };
      const coin = `${funding.txid}.0`;

      // The refused payment: the stub's broadcaster refuses the next post.
      await stub('/reject', { count: 1 });
      const sent = run(walletC, ['--json', 'send', '--allow-pending', 'received', walletA.address, String(PAY)]);
      const after = await stub('/reject');
      await stub('/reject', { count: 0 });
      assert(after.rejected.length === 1, `the stub refused one post, refused ${JSON.stringify(after)}`);
      const txid = after.rejected[0];
      console.log(`       refused ${txid.slice(0, 16)}... (send exit ${sent.status})`);
      const word = sql(walletC, `SELECT t.status || '/' || r.status FROM transactions t JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.txid = '${txid}'`);
      assert(word === 'sending/unsent', `the refused payment stays sending, its request unsent: ${word}`);
      const spent = sql(walletC, `SELECT o.spendable FROM outputs o JOIN transactions s ON s.transaction_id = o.transaction_id JOIN transactions p ON p.transaction_id = o.spent_by WHERE s.txid = '${funding.txid}' AND p.txid = '${txid}'`);
      assert(spent === '0', `C's coin is spent by the refused payment: ${spent}`);
      // Past `reconcile-broadcasts`' ten-minute line for a `sending` row.
      sql(walletC, `UPDATE transactions SET created_at = datetime(created_at, '-1 hour') WHERE txid = '${txid}'`);

      const health0 = await walletC.client.get('health');
      assert(health0.refusalHolds && health0.refusalHolds.open === 0, `no hold before: ${JSON.stringify(health0)}`);

      // 1. The hold opens: nothing returned.
      const balanceBefore = parseCliJson(run(walletC, ['--json', 'balance']).stdout);
      const reconciled = run(walletC, ['reconcile-broadcasts', '--execute']);
      console.log(`       reconcile-broadcasts --execute: ${reconciled.stdout.split('\n').slice(-1)[0]}`);
      assert(reconciled.status === 0, `reconcile-broadcasts exits 0: ${reconciled.stderr}`);
      const holds = parseCliJson(run(walletC, ['--json', 'actions', '--held']).stdout);
      const held = (holds.held || []).find(h => h.txid === txid);
      assert(held, `actions --held lists ${txid}: ${JSON.stringify(holds)}`);
      assert(held.heldSatoshis === COIN && held.heldInputs === 1 && held.road === 'reconcile-broadcasts',
        `the hold holds C's coin, ${COIN} sats in 1 input, by reconcile-broadcasts: ${JSON.stringify(held)}`);
      assert(holds.heldTotal && holds.heldTotal.payments === 1 && holds.heldTotal.heldSatoshis === COIN,
        `the total names one hold: ${JSON.stringify(holds.heldTotal)}`);
      const balance = parseCliJson(run(walletC, ['--json', 'balance']).stdout);
      assert(balance.heldByRefusedPayments && balance.heldByRefusedPayments.count === 1
        && balance.heldByRefusedPayments.satoshis === COIN, `balance names the held sum: ${JSON.stringify(balance)}`);
      assert(balance.satoshis === balanceBefore.satoshis, `the held coin was not returned: ${balanceBefore.satoshis} -> ${balance.satoshis}`);
      const text = run(walletC, ['balance']).stdout;
      assert(text.includes(`held by 1 refused payment(s): ${COIN} satoshis`), `balance prints the held line: ${text}`);
      let refusal = null;
      try {
        await walletC.client.createAction([{ lockingScript: '76a914' + '00'.repeat(20) + '88ac', satoshis: balance.satoshis + 1, outputDescription: 'E2E.36 over' }], 'E2E.36 over the held sum');
      } catch (e) { refusal = e; }
      assert(refusal && refusal.status === 402, `a spend over the offered sum is 402: ${refusal && refusal.message}`);
      assert(refusal.body.code === 'INSUFFICIENT_FUNDS', `402 INSUFFICIENT_FUNDS: ${JSON.stringify(refusal.body)}`);
      assert(String(refusal.body.message).includes(`${COIN} sats are held by 1 refused payment(s)`), `the 402 names the held sum: ${refusal.body.message}`);
      const listed = (refusal.body.held || []).find(h => h.outpoint === coin);
      console.log(`       402: offered ${refusal.body.offeredSatoshis}; C's coin ${listed ? `listed held: ${listed.reason}` : 'not a candidate (its column reads spent by the payment)'}`);
      assert(listed && listed.reason.includes(txid), `the 402 lists C's coin in held, naming the payment: ${JSON.stringify(refusal.body.held)}`);
      assert(!(refusal.body.offeredSatoshis > balance.satoshis), `the held coin is not offered: ${refusal.body.offeredSatoshis}`);
      const health1 = await walletC.client.get('health');
      assert(health1.refusalHolds.open === 1 && health1.refusalHolds.satoshis === COIN, `GET /health names one open hold: ${JSON.stringify(health1.refusalHolds)}`);

      // 2. cleanup-abandoned leaves it held and says so.
      const cleaned = run(walletC, ['cleanup-abandoned', '--execute']);
      assert(cleaned.status === 0, `cleanup-abandoned exits 0: ${cleaned.stderr}`);
      const stillHeld = parseCliJson(run(walletC, ['--json', 'actions', '--held']).stdout);
      assert((stillHeld.held || []).some(h => h.txid === txid), 'cleanup-abandoned leaves the hold open');
      assert(/held/i.test(cleaned.stdout), `cleanup-abandoned says the payment is held: ${cleaned.stdout}`);

      // 3. The dry run writes nothing.
      const rowsBefore = recordRows(walletC);
      const dry = run(walletC, ['release-held', txid]);
      assert(dry.status === 0, `the dry run exits 0: ${dry.stderr}`);
      assert(dry.stdout.includes("Anyone who holds this payment's bytes can still post it."), `the dry run warns: ${dry.stdout}`);
      assert(dry.stdout.includes('dry run: nothing written; add --execute to release'), `the dry run's last line: ${dry.stdout}`);
      assert(recordRows(walletC) === rowsBefore, 'the dry run wrote nothing to the record');

      // 4. The release, on the fresh absence.
      const released = run(walletC, ['release-held', txid, '--execute']);
      console.log(`       release-held --execute: exit ${released.status}: ${released.stdout}`);
      assert(released.status === 0, `release-held --execute exits 0: ${released.stdout} ${released.stderr}`);
      assert(released.stdout.includes(`released: ${txid} (${COIN} sats in 1 input(s))`), `the released line: ${released.stdout}`);
      const ended = sql(walletC, `SELECT ended_by FROM refusal_holds WHERE txid = '${txid}'`);
      assert(ended === 'operator', `the hold ended by the operator: ${ended}`);
      const failed = sql(walletC, `SELECT status FROM transactions WHERE txid = '${txid}'`);
      assert(failed === 'failed', `the payment is retired: ${failed}`);
      const restored = sql(walletC, `SELECT o.spendable || '/' || IFNULL(o.spent_by, '') FROM outputs o JOIN transactions s ON s.transaction_id = o.transaction_id WHERE s.txid = '${funding.txid}' AND o.vout = 0`);
      const balanceAfter = parseCliJson(run(walletC, ['--json', 'balance']).stdout);
      console.log(`       C's coin after the release: spendable/spent_by ${restored}; balance ${balance.satoshis} -> ${balanceAfter.satoshis}`);
      assert(balanceAfter.heldByRefusedPayments === undefined, `balance names no hold after: ${JSON.stringify(balanceAfter)}`);
      // The retire's rule: back at once on an explorer's clean unspent, else
      // asked again by the locked-input re-check and never offered before.
      // Behind the wall the wallet library's own explorer providers take no
      // base address, so their ask cannot be answered and is never read as
      // unspent: the coin waits for the re-check, and that branch alone is
      // asserted here. The coin-back branch is pinned by the unit witnesses
      // `release_held_execute_releases_on_a_fresh_definitive_absence` (T30)
      // and `the_librarys_chain_retire_restores_a_held_input_and_the_gate_still_holds_it`
      // (R10) until those providers take a base address behind the wall.
      const recheck = sql(walletC, `SELECT c.last_verdict FROM locked_input_checks c JOIN outputs o ON o.output_id = c.output_id JOIN transactions s ON s.transaction_id = o.transaction_id WHERE s.txid = '${funding.txid}' AND o.vout = 0`);
      assert(restored.startsWith('0/') && recheck !== '', `C's coin waits for the re-check: ${restored}, verdict ${recheck}`);
      assert(balanceAfter.satoshis === 0, `a coin waiting for the re-check is not offered: balance ${balanceAfter.satoshis}`);

      // 5. A second release is refused.
      const again = run(walletC, ['release-held', txid, '--execute']);
      assert(again.status !== 0, `a second release exits non-zero: ${again.status}`);
      assert(again.stdout.includes(`release-held refused: ${txid} has no open hold`), `refused no_hold: ${again.stdout}`);
      const againJson = run(walletC, ['--json', 'release-held', txid, '--execute']);
      assert(parseCliJson(againJson.stdout).holds[0].refused === 'no_hold', `--json names no_hold: ${againJson.stdout}`);

      // 6. GET /health after.
      const health2 = await walletC.client.get('health');
      assert(health2.refusalHolds.open === 0 && health2.refusalHolds.satoshis === 0, `GET /health names no hold after: ${JSON.stringify(health2.refusalHolds)}`);

      return { txid, held: COIN, released: true, coinAfter: `re-check (${recheck})`, listedIn402: Boolean(listed), path: 'CLI' };
    } catch (e) {
      keep = true;
      throw e;
    } finally {
      await stub('/reject', { count: 0 }).catch(() => {});
      teardownWallet(walletC, { keep });
    }
  },
};
