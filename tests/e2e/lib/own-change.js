/**
 * What scenarios 38 and 39 share: one received coin whose payment came from a
 * mined coin and is in no block yet, and a caller that names no word.
 */
const { execFileSync } = require('child_process');
const path = require('path');
const { startWallet, teardownWallet } = require('./setup');
const { WalletClient, ANYONE_KEY, buildP2PKH } = require('./wallet-client');
const hermetic = require('./hermetic');

/** The two modes a person runs, each a wallet of its own, played at once. */
const SEATS = [
  { mode: 'serve', port: parseInt(process.env.WALLET_C_PORT || '3372'), name: 'wallet-C' },
  { mode: 'daemon', port: parseInt(process.env.WALLET_D_PORT || '3374'), name: 'wallet-D' },
];
/** The payer of both, stopped once it has paid. */
const PAYER_PORT = parseInt(process.env.WALLET_P_PORT || '3375');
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

/**
 * Pays each of `wallets` one coin of `satoshis`, in one payment of a payer
 * whose only coin the stub has mined: the payment's parent is proven in the
 * bundle handed over, a node holds the payment, and it is in no block. One
 * coin for both, because the stub mines coinbases, and the wallet library
 * reads two coinbases in one store as rivals for one input. Answers its txid.
 */
async function payFromMined(wallets, satoshis) {
  const payer = await startWallet(PAYER_PORT, 'wallet-P');
  try {
    const mint = { fund: (script, sats) => stub('/fund', { script, satoshis: sats }) };
    await hermetic.seedFunder(mint, payer, wallets.length * satoshis + 1_000);
    const scripts = await Promise.all(wallets.map(async (wallet) =>
      buildP2PKH((await wallet.client.getPublicKey([2, '3241645161d8'], 'SfKxPIJNgdI= NaGLC6fMH50=', ANYONE_KEY, true)).publicKey)));
    const outputs = scripts.map(lockingScript => ({ lockingScript, satoshis, outputDescription: 'one coin' }));
    const sent = await payer.client.createAction(outputs, 'one coin each');
    await Promise.all(wallets.map((wallet, outputIndex) => wallet.client.internalizeAction(sent.tx, [{
      outputIndex,
      protocol: 'wallet payment',
      paymentRemittance: { derivationPrefix: 'SfKxPIJNgdI=', derivationSuffix: 'NaGLC6fMH50=', senderIdentityKey: ANYONE_KEY },
    }], `one coin of ${satoshis}`)));
    return sent.txid;
  } finally {
    teardownWallet(payer);
  }
}

/** `sats` to another party from the wallet on `port`: the txid, or the refusal. */
async function pay(seat, sats, opts = {}) {
  try {
    const made = await new WalletClient(seat.port, seat.name).createAction([{ lockingScript: OUTSIDE, satoshis: sats, outputDescription: 'own change' }], 'own change', opts);
    return { txid: made.txid };
  } catch (e) { return { status: e.status, code: e.body?.code, message: e.message }; }
}

/**
 * Plays `scene(wallet, seat, txid)` under each mode, both at once: each wallet
 * started with `env` and holding the one coin of `satoshis` that `txid` pays
 * it. When a scene fails both directories are kept; every failure is thrown
 * once both have ended, each naming its mode.
 */
async function underBothModes(env, satoshis, scene) {
  const wallets = [];
  let keep = true;
  try {
    for (const seat of SEATS) wallets.push(await startWallet(seat.port, seat.name, { env, mode: seat.mode }));
    const txid = await payFromMined(wallets, satoshis);
    const played = await Promise.allSettled(SEATS.map((seat, i) => scene(wallets[i], seat, txid)));
    const failed = played.flatMap((p, i) => (p.status === 'rejected' ? [`under ${SEATS[i].mode}: ${p.reason.message}`] : []));
    if (failed.length > 0) throw new Error(failed.join('\n       '));
    keep = false;
    return played.map(p => p.value);
  } finally {
    for (const wallet of wallets) teardownWallet(wallet, { keep });
  }
}

module.exports = { sleep, sql, stub, pay, underBothModes };
