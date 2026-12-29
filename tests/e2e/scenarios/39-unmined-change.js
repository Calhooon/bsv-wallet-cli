/**
 * E2E.39: a payment is spent before its block, and so is its change (#746).
 *
 * At the default (`RECEIVED_TAKE` unset), under `serve` and under `daemon`:
 * one coin, paid from a mined coin, that a node holds and no block does. Its
 * owner names nothing.
 *   1. a plain spend takes it, and the library labels that action;
 *   2. a second plain spend takes its change at once, with no label;
 *   3. nothing was mined meanwhile: both stand on the node's word.
 * Hermetic alone (the stub mines the payer's coin). Not run in a recording,
 * whose wallets make no pass (lib/record.js). Cost: 0 sats of mainnet.
 */
const hermetic = require('../lib/hermetic');
const record = require('../lib/record');
const { sql, stub, pay, underBothModes } = require('../lib/own-change');

const COIN = 4_000;
const PAY = 500;

module.exports = {
  name: 'unmined-change',
  description: 'under serve and daemon, a received coin no block holds is spent plain, then its change at once',

  async run(walletA, walletB, assert) {
    if (!hermetic.enabled || record.enabled) {
      console.log('       hermetic alone, and not in a recording: the stub mines the payer\'s coin');
      return { skipped: 'hermetic alone, not recorded' };
    }
    const [txid] = await underBothModes({}, COIN, async (wallet, seat, got) => {
      const first = await pay(seat, PAY);
      const second = await pay(seat, PAY);
      console.log(`       ${seat.mode}: the coin ${first.txid ? 'spent' : `${first.status} ${first.code}`}, its change ${second.txid ? 'spent' : `${second.status} ${second.code}`}`);
      assert(first.txid, `the received coin is spent plain with no block: ${JSON.stringify(first)}`);
      assert(second.txid, `its change is spent plain at once: ${JSON.stringify(second)}`);

      const chain = (await stub('/stats')).chain;
      const stands = sql(wallet, `SELECT status, proven_tx_id IS NULL FROM transactions WHERE txid = '${got}'`);
      assert(stands === 'unproven|1', `no proof of the coin's payment is held at height ${chain.height}: ${stands}`);
      const labelled = sql(wallet, "SELECT t.txid FROM transactions t JOIN tx_labels_map m ON m.transaction_id = t.transaction_id JOIN tx_labels l ON l.tx_label_id = m.tx_label_id WHERE l.label = 'underreceivedrule' AND m.is_deleted = 0");
      assert(labelled === first.txid, `the action given the received coin alone is labelled: ${labelled}`);
      return second.txid;
    });
    return { txid, wocConfirmed: 'n/a' };
  },
};
