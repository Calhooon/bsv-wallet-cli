/**
 * E2E.38: a person's own change under `serve`, with no word of theirs (#746).
 *
 * A third wallet, C (:3372), runs `serve` alone, its pass every five seconds,
 * at `RECEIVED_TAKE=nodeCounted`: at the default no change waits (scenario 39).
 * A pays it one coin, the stub mines it, and C spends it plain: no
 * `allowPending`, nothing named. What is left is C's own change, which stands
 * on a received coin. The wallet library offers such change to a plain spend
 * once it holds the received coin's proof, which it stores up to the height
 * its proof gate stands at: a height two looks at the tip agreed on, a minute
 * apart whatever the pass's interval.
 *   1. C's tracker reads the coin mined, and it is asked for plain until it is
 *      spent: every answer before is the 402, and it comes inside three
 *      minutes of the block;
 *   2. its change is then spent plain;
 *   3. the library then holds the coin's payment `completed`, with its proof,
 *      under a gate no higher than the stub's tip.
 * Hermetic alone (the stub mines on demand). Not run in a recording, whose
 * wallets make no pass (lib/record.js). Cost: 0 sats of mainnet.
 */
const { execFileSync } = require('child_process');
const path = require('path');
const { startWallet, teardownWallet } = require('../lib/setup');
const { WalletClient } = require('../lib/wallet-client');
const hermetic = require('../lib/hermetic');
const record = require('../lib/record');

const C_PORT = parseInt(process.env.WALLET_C_PORT || '3372');
const COIN = 4_000;
const PAY = 500;
const WITHIN_SECS = 180;
/** Another party's P2PKH script. */
const OUTSIDE = '76a914' + '5e'.repeat(20) + '88ac';

const sleep = (secs) => new Promise(r => setTimeout(r, secs * 1000));

/** `sqlite3` over `wallet`'s store, read only: its output. */
function sql(wallet, statement) {
  return execFileSync('sqlite3', ['-readonly', '-cmd', '.timeout 5000', path.join(wallet.dir, 'wallet.db'), statement], { encoding: 'utf-8' }).trim();
}

/** One call to the stub's own routes. */
async function stub(route, body) {
  const resp = await fetch(`${hermetic.bases.stub}${route}`, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!resp.ok) throw new Error(`stub ${route}: ${resp.status} ${await resp.text()}`);
  return resp.json();
}

module.exports = {
  name: 'serve-change',
  description: 'under serve alone at RECEIVED_TAKE=nodeCounted, the change of a mined received coin is spent with no word of the caller',

  async run(walletA, walletB, assert) {
    if (!hermetic.enabled || record.enabled) {
      console.log('       hermetic alone, and not in a recording: the stub mines on demand and the wallet makes its passes');
      return { skipped: 'hermetic alone, not recorded' };
    }
    const walletC = await startWallet(C_PORT, 'wallet-C', {
      env: { RECEIVED_TAKE: 'nodeCounted', BROADCAST_RECONCILE_INTERVAL_SECS: '5', TRACKER_AGE_SECS: '5' },
    });
    let keep = false;
    try {
      // A client that names no word of its own.
      const plain = new WalletClient(C_PORT, 'wallet-C');
      const pay = async () => {
        try {
          const made = await plain.createAction([{ lockingScript: OUTSIDE, satoshis: PAY, outputDescription: 'E2E.38 plain' }], 'E2E.38 plain');
          return { txid: made.txid };
        } catch (e) { return { status: e.status, code: e.body?.code, message: e.message }; }
      };

      const got = await walletA.client.transferTo(walletC.client, COIN, 'E2E.38 the one coin');
      await stub('/mine', {});
      const mined = Date.now();
      const since = () => Math.round((Date.now() - mined) / 1000);

      // 1. The received coin, plain, once the tracker reads it mined.
      const word = () => sql(walletC, `SELECT word FROM tracker_states WHERE txid = '${got.txid}'`);
      while (word() !== 'mined' && since() < 60) await sleep(1);
      assert(word() === 'mined', `C's tracker reads the coin mined within a minute: ${word()}`);
      let first = await pay();
      let refused = 0;
      while (!first.txid && since() < WITHIN_SECS) {
        assert(first.status === 402 && first.code === 'INSUFFICIENT_FUNDS', `refused only for want of coins: ${JSON.stringify(first)}`);
        refused += 1;
        await sleep(2);
        first = await pay();
      }
      const waited = since();
      assert(first.txid, `the received coin is spent plain within ${WITHIN_SECS} s of the block: ${JSON.stringify(first)}`);
      console.log(`       the coin was spent plain ${waited} s after the block, ${refused} refusal(s) before`);
      const coins = sql(walletC, 'SELECT count(*) FROM outputs WHERE spendable = 1 AND basket_id IS NOT NULL');
      assert(coins === '1', `C holds its change and nothing else: ${coins} coins`);

      // 2. Its change, plain.
      const answer = await pay();
      assert(answer.txid, `the change is spent plain: ${JSON.stringify(answer)}`);

      // 3. What the library holds.
      const held = sql(walletC, `SELECT status, proven_tx_id IS NOT NULL FROM transactions WHERE txid = '${got.txid}'`);
      assert(held === 'completed|1', `the library holds the coin's proof: ${held}`);
      const gate = Number(sql(walletC, "SELECT value FROM monitor_state WHERE key = 'max_acceptable_proof_height'"));
      const { chain } = await stub('/stats');
      assert(gate > 0 && gate <= chain.height, `the gate ${gate} is at or below the tip ${chain.height}`);

      // What is left goes back to A.
      const left = await walletC.client.balance();
      const back = await walletC.client.transferTo(walletA.client, left - 300, 'E2E.38 back to A', { allowPending: 'received' });
      assert(back.txid, 'what is left goes back to A');
      return { txid: answer.txid, wocConfirmed: 'n/a' };
    } catch (e) {
      keep = true;
      throw e;
    } finally {
      teardownWallet(walletC, { keep });
    }
  },
};
