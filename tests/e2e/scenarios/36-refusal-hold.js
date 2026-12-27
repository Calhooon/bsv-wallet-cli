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
 *   0. `send` says it is not settled, exit 3 and `NOT_SETTLED`, not to be
 *      paid again, and opens the hold itself (#746);
 *   1. `reconcile-broadcasts --execute` leaves that hold: the coin is not
 *      returned; `balance` names the held line and leaves its sum out of
 *      `satoshis`; `actions --held` lists it; a `createAction` over the
 *      offered sum is the 402 with the held clause;
 *   2. `cleanup-abandoned --execute` leaves it held and says so;
 *   3. `release-held <txid>` writes nothing (the record's rows before and
 *      after) and prints the warning;
 *   4. `release-held <txid> --execute` is refused `post_unanswered`, exit
 *      non-zero, naming the two broadcasters that received the payment and
 *      never answered (the wall keeps Bitails and WhatsOnChain from
 *      answering a post, as a fault would): either may still hold it (#746).
 *      The hold stands, the payment and its request keep their words, C's
 *      coin stays spent by it, and `balance` still names the hold. The dry
 *      run of step 3 names them too. Then the wallet offers the payment
 *      again (`bsv-wallet tick`, the wallet library's pass, twice, one age
 *      apart: the stub refuses each and the two are silent again). After each
 *      the refusal names the same two and never the stub's broadcaster, whose
 *      refusal the library's record of the posts keeps as "keeps nothing"
 *      (its table's ARC and Arcade row: the word `REJECTED`);
 *   5. with that offer made one age threshold after the unanswered post
 *      (`TRACKER_AGE_SECS` set to one second for the command) the wait is
 *      over, and the release meets the next refusal, `not_answered`, naming
 *      the status sources that did not answer: the wallet library retires
 *      nothing until every one of them has answered, and behind the wall its
 *      own WhatsOnChain and Bitails providers cannot (toolbox #98);
 *      `--json` names the code. The release itself is pinned by the unit
 *      witness `release_held_execute_releases_on_a_fresh_definitive_absence`
 *      (T30) until those providers take a base address behind the wall;
 *   6. `GET /health` names one open hold, before and after;
 *   7. the other side, a payment handed to C that no broadcaster takes: the
 *      reference's own client (`@bsv/sdk`'s `HTTPWalletJSON`, the version
 *      LOW's app uses) calls `internalizeAction` and throws its review-actions
 *      error with `sending`; the same again while it is held.
 * Hermetic alone: no real broadcaster is told to refuse. Cost: 0 sats (C's
 * coin is the stub's).
 */
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');
const { startWallet, teardownWallet, parseCliJson, BSV } = require('../lib/setup');
const { ANYONE_KEY, E2E_ORIGIN, buildP2PKH } = require('../lib/wallet-client');
const hermetic = require('../lib/hermetic');
const record = require('../lib/record');

const C_PORT = parseInt(process.env.WALLET_C_PORT || '3372');
const COIN = 6_000;
const PAY = 1_000;

/** A command in `wallet`'s directory, `env` added to its environment: its exit status, stdout and stderr. */
function run(wallet, args, env = {}) {
  // `tick`'s log is not recorded: it names the stub's tip by a hash made of the clock, and the
  // library lists its call history in a map's order.
  const r = record.command(BSV, args, { cwd: wallet.dir, env: { ...process.env, ...env }, log: args[0] !== 'tick' });
  return { status: r.status, stdout: r.stdout.trim(), stderr: r.stderr.trim() };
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
  description: 'a refused payment absent everywhere is held, listed, refused at the gate, and kept while a broadcaster or a status source does not answer',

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

      const health0 = await walletC.client.get('health');
      assert(health0.refusalHolds && health0.refusalHolds.open === 0, `no hold before: ${JSON.stringify(health0)}`);

      // The refused payment: the stub's broadcaster refuses the next post.
      await stub('/reject', { count: 1 });
      const sent = run(walletC, ['--json', 'send', '--allow-pending', 'received', walletA.address, String(PAY)]);
      const after = await stub('/reject');
      await stub('/reject', { count: 0 });
      assert(after.rejected.length === 1, `the stub refused one post, refused ${JSON.stringify(after)}`);
      const txid = after.rejected[0];
      console.log(`       refused ${txid.slice(0, 16)}... (send exit ${sent.status})`);
      // Two broadcasters never answered: not settled, never "NOT sent", and held by the send itself.
      assert(sent.status === 3, `send exits 3, not settled: ${sent.status} ${sent.stdout} ${sent.stderr}`);
      const told = parseCliJson(sent.stdout);
      assert(told.code === 'NOT_SETTLED' && told.txid === txid, `send --json says NOT_SETTLED: ${sent.stdout}`);
      assert(told.message.includes('Bitails, WoC received it and never answered') && told.message.includes('DO NOT PAY AGAIN'),
        `send says who never answered, and not to pay again: ${told.message}`);
      const healthSent = await walletC.client.get('health');
      assert(healthSent.refusalHolds.open === 1 && healthSent.refusalHolds.holds[0].txid === txid, `the send opened the hold: ${JSON.stringify(healthSent)}`);
      const word = sql(walletC, `SELECT t.status || '/' || r.status FROM transactions t JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.txid = '${txid}'`);
      assert(word === 'sending/unsent', `the refused payment stays sending, its request unsent: ${word}`);
      const spent = sql(walletC, `SELECT o.spendable FROM outputs o JOIN transactions s ON s.transaction_id = o.transaction_id JOIN transactions p ON p.transaction_id = o.spent_by WHERE s.txid = '${funding.txid}' AND p.txid = '${txid}'`);
      assert(spent === '0', `C's coin is spent by the refused payment: ${spent}`);
      // Past `reconcile-broadcasts`' ten-minute line for a `sending` row.
      sql(walletC, `UPDATE transactions SET created_at = datetime(created_at, '-1 hour') WHERE txid = '${txid}'`);

      // 1. The hold stands: nothing returned.
      const balanceBefore = parseCliJson(run(walletC, ['--json', 'balance']).stdout);
      const reconciled = run(walletC, ['reconcile-broadcasts', '--execute']);
      console.log(`       reconcile-broadcasts --execute: ${reconciled.stdout.split('\n').slice(-1)[0]}`);
      assert(reconciled.status === 0, `reconcile-broadcasts exits 0: ${reconciled.stderr}`);
      const holds = parseCliJson(run(walletC, ['--json', 'actions', '--held']).stdout);
      const held = (holds.held || []).find(h => h.txid === txid);
      assert(held, `actions --held lists ${txid}: ${JSON.stringify(holds)}`);
      assert(held.heldSatoshis === COIN && held.heldInputs === 1 && held.road === 'createAction',
        `the hold holds C's coin, ${COIN} sats in 1 input, opened by the send's own follow-up: ${JSON.stringify(held)}`);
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
      // The two broadcasters behind the wall never answered the post: the dry run says what that means.
      assert(dry.stdout.includes('Bitails, WoC received this payment and never answered, and may still hold it.'), `the dry run names who never answered: ${dry.stdout}`);
      assert(dry.stdout.includes('they have been paid twice'), `the dry run says the payee may be paid twice: ${dry.stdout}`);
      assert(dry.stdout.includes('only while `bsv-wallet daemon` runs; under `serve` nothing asks'), `the dry run says who asks afterwards: ${dry.stdout}`);
      assert(recordRows(walletC) === rowsBefore, 'the dry run wrote nothing to the record');

      // 4. The release is refused while a broadcaster that received the payment has not answered.
      const words = () => sql(walletC, `SELECT t.status || '/' || r.status FROM transactions t JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.txid = '${txid}'`);
      const coinRow = () => sql(walletC, `SELECT o.spendable || '/' || (o.spent_by = (SELECT transaction_id FROM transactions WHERE txid = '${txid}')) FROM outputs o JOIN transactions s ON s.transaction_id = o.transaction_id WHERE s.txid = '${funding.txid}' AND o.vout = 0`);
      // Read here, not before the 402: that spend's guard took the payment's own change out of the sum.
      const balanceHeld = parseCliJson(run(walletC, ['--json', 'balance']).stdout);
      /** Nothing moved: the hold open, the payment's words, C's coin and the balance as they were. */
      const untouched = (when) => {
        const open = sql(walletC, `SELECT IFNULL(ended_by, 'open') FROM refusal_holds WHERE txid = '${txid}'`);
        assert(open === 'open', `${when}: the hold stands: ${open}`);
        assert(words() === 'sending/unsent', `${when}: the payment and its request keep their words: ${words()}`);
        assert(coinRow() === '0/1', `${when}: C's coin stays spent by the payment: ${coinRow()}`);
        const balanceAfter = parseCliJson(run(walletC, ['--json', 'balance']).stdout);
        assert(balanceAfter.satoshis === balanceHeld.satoshis && balanceAfter.heldByRefusedPayments
          && balanceAfter.heldByRefusedPayments.satoshis === COIN, `${when}: balance is as it was and names the hold: ${JSON.stringify(balanceHeld)} -> ${JSON.stringify(balanceAfter)}`);
      };
      const silent = run(walletC, ['release-held', txid, '--execute']);
      console.log(`       release-held --execute: exit ${silent.status}: ${silent.stdout}`);
      assert(silent.status !== 0, `release-held --execute exits non-zero while a broadcaster has not answered: ${silent.stdout}`);
      assert(silent.stdout.includes(`release-held refused: Bitails, WoC received ${txid}`), `the refusal names the broadcasters that never answered: ${silent.stdout}`);
      assert(silent.stdout.includes('never answered, and may still hold it'), `the refusal says they may still hold it: ${silent.stdout}`);
      assert(!silent.stdout.includes('released:'), `nothing is released: ${silent.stdout}`);
      const silentJson = run(walletC, ['--json', 'release-held', txid, '--execute']);
      assert(parseCliJson(silentJson.stdout).holds[0].refused === 'post_unanswered', `--json names post_unanswered: ${silentJson.stdout}`);
      untouched('post_unanswered');

      // The wallet offers the payment again: the wallet library's pass, once (`tick`). Its schedule
      // is brought due in C's store; the stub's broadcaster refuses the offer and the two behind
      // the wall are silent again. The library records the offer on the payment's request.
      const age = { TRACKER_AGE_SECS: '1' };
      for (const nth of [1, 2]) {
        sql(walletC, `UPDATE proven_tx_reqs SET created_at = datetime(created_at, '-1 hour'), history = json_set(history, '$.offers.lastAt', '2026-01-01T00:00:00Z') WHERE txid = '${txid}'`);
        await new Promise(resolve => setTimeout(resolve, 1500));
        await stub('/reject', { count: 1 });
        const ticked = run(walletC, ['tick']);
        const offered = await stub('/reject');
        await stub('/reject', { count: 0 });
        assert(offered.rejectNext === 0, `offer ${nth}: the pass offered the payment again and the stub refused it (tick exit ${ticked.status}): ${ticked.stdout} ${ticked.stderr}`);
        const offers = sql(walletC, `SELECT COUNT(*) FROM proven_tx_reqs r, json_each(r.history, '$.notes') n WHERE r.txid = '${txid}' AND json_extract(n.value, '$.what') = 'sendWaitingHint'`);
        assert(offers === String(nth), `the library recorded offer ${nth} on the request: ${offers}`);
        untouched(`offered again (${nth})`);
        // The wallet's own wait stands under the default age, for the two that never answered alone.
        const waits = run(walletC, ['release-held', txid, '--execute']);
        assert(waits.status !== 0 && waits.stdout.includes(`release-held refused: Bitails, WoC received ${txid}`), `offer ${nth}: the two that never answered are waited for, and no other: ${waits.stdout}`);
      }

      // 5. One age threshold after the unanswered posts an offer went unanswered too: the wait
      // is over, and the release is refused while a status source does not answer.
      const refused = run(walletC, ['release-held', txid, '--execute'], age);
      console.log(`       release-held --execute, offered again: exit ${refused.status}: ${refused.stdout}`);
      assert(refused.status !== 0, `release-held --execute exits non-zero with a source down: ${refused.stdout}`);
      assert(refused.stdout.includes(`release-held refused: whether ${txid} is still on the network could not be read`), `the refusal says what could not be read: ${refused.stdout}`);
      for (const source of ['WhatsOnChain', 'Bitails']) {
        assert(refused.stdout.includes(source), `the refusal names ${source}, which did not answer: ${refused.stdout}`);
      }
      assert(!refused.stdout.includes('released:'), `nothing is released: ${refused.stdout}`);
      const again = run(walletC, ['--json', 'release-held', txid, '--execute'], age);
      assert(again.status !== 0, `asked again it exits non-zero: ${again.status}`);
      assert(parseCliJson(again.stdout).holds[0].refused === 'not_answered', `--json names not_answered: ${again.stdout}`);
      untouched('not_answered');
      // Without the offer one age after the post (the default threshold, ten minutes), the wait stands.
      const early = run(walletC, ['--json', 'release-held', txid, '--execute']);
      assert(parseCliJson(early.stdout).holds[0].refused === 'post_unanswered', `under the default age the wait stands: ${early.stdout}`);

      // 6. GET /health after.
      const health2 = await walletC.client.get('health');
      assert(health2.refusalHolds.open === 1 && health2.refusalHolds.satoshis === COIN, `GET /health still names the hold: ${JSON.stringify(health2.refusalHolds)}`);

      // 7. A payment to C no broadcaster takes, read by the reference's client.
      const { HTTPWalletJSON } = require('@bsv/sdk');
      const sdk = JSON.parse(fs.readFileSync(path.join(__dirname, '../node_modules/@bsv/sdk/package.json'), 'utf-8')).version;
      assert(sdk === '2.1.4', `the client is the pinned @bsv/sdk 2.1.4: ${sdk}`);
      const [prefix, suffix] = ['e2e36', 'held'].map(w => Buffer.from(w).toString('base64'));
      const toC = await walletC.client.getPublicKey([2, '3241645161d8'], `${prefix} ${suffix}`, ANYONE_KEY, true);
      // Signed by A and never posted by it: C's own post is the first.
      const handed = await walletA.client.createAction([{
        lockingScript: buildP2PKH(toC.publicKey), satoshis: PAY, outputDescription: 'E2E.36 handed to C',
      }], 'E2E.36 a payment handed to C', { noSend: true });
      const client = new HTTPWalletJSON(E2E_ORIGIN, walletC.client.base, record.fetchAs('wallet-C'));
      const take = async () => {
        try {
          return { answered: await client.internalizeAction({
            tx: handed.tx,
            outputs: [{ outputIndex: 0, protocol: 'wallet payment', paymentRemittance: { derivationPrefix: prefix, derivationSuffix: suffix, senderIdentityKey: ANYONE_KEY } }],
            description: 'E2E.36 a payment no broadcaster takes',
          }) };
        } catch (e) { return { thrown: e }; }
      };
      await stub('/reject', { count: 5 });
      for (const time of ['first', 'again']) {
        const { answered, thrown } = await take();
        assert(thrown, `${time}: a held payment is not an answer: ${JSON.stringify(answered)}`);
        console.log(`       @bsv/sdk ${sdk} (${time}): threw ${thrown.name}, code ${thrown.code}: ${thrown.message}`);
        assert(thrown.name === 'WERR_REVIEW_ACTIONS' && thrown.code === 5, `${time}: the client's review-actions error: ${thrown.name} ${thrown.message}`);
        assert(thrown.txid === handed.txid, `${time}: it names the payment: ${thrown.txid}`);
        const [sent] = thrown.sendWithResults;
        assert(thrown.sendWithResults.length === 1 && sent.txid === handed.txid && sent.status === 'sending',
          `${time}: sendWithResults say sending: ${JSON.stringify(thrown.sendWithResults)}`);
        assert(thrown.reviewActionResults.length === 1 && thrown.reviewActionResults[0].txid === handed.txid,
          `${time}: one review of the payment: ${JSON.stringify(thrown.reviewActionResults)}`);
      }
      await stub('/reject', { count: 0 });
      const stands = await walletC.client.get(`tx/${handed.txid}`);
      assert(stands.received && stands.received.state === 'held', `GET /tx names it held: ${JSON.stringify(stands)}`);
      const aborted = run(walletA, ['abort-action', handed.txid]);
      assert(aborted.status === 0, `A takes its unsent payment back: ${aborted.stdout} ${aborted.stderr}`);

      return { txid, held: COIN, released: false, refusedWith: 'post_unanswered, then not_answered', listedIn402: Boolean(listed), path: 'CLI' };
    } catch (e) {
      keep = true;
      throw e;
    } finally {
      await stub('/reject', { count: 0 }).catch(() => {});
      teardownWallet(walletC, { keep });
    }
  },
};
