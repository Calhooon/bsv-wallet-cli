/**
 * E2E.37: a payer's two calls and the bytes on the wire, through the
 * reference's own client (`@bsv/sdk`'s `HTTPWalletJSON`, pinned in
 * `tests/e2e/package.json`).
 *
 *   1. A prepares a payment to B with `noSend: true`: it is `nosend`, its
 *      input reserved. A call carrying only `sendWith: [txid]` sends exactly
 *      it: the answer is `sendWithResults` alone, one `unproven` entry, and
 *      the store gains no action. The same again answers the same. B takes
 *      the payment in.
 *   2. Under `acceptDelayedBroadcast: true` the same call queues the payment
 *      (`sending`) and builds nothing; asked again without the delay it is
 *      sent.
 *   3. Door by door, every byte member of an answer is an array of numbers,
 *      and a byte member of a request is read as one: the same call with hex
 *      text there is 400 `VALIDATION_ERROR`.
 * Cost: fees only (two payments, one signed template aborted).
 */
const { execFileSync } = require('child_process');
const path = require('path');
const { ANYONE_KEY, E2E_ORIGIN, buildP2PKH } = require('../lib/wallet-client');
const record = require('../lib/record');

const PAY = 1_000;
const [PREFIX, SUFFIX] = ['e2e37', 'prepared'].map(w => Buffer.from(w).toString('base64'));

/** `sqlite3` over `wallet`'s store: its output. */
function sql(wallet, statement) {
  return execFileSync('sqlite3', ['-readonly', path.join(wallet.dir, 'wallet.db'), statement], { encoding: 'utf-8' }).trim();
}

const isBytes = v => Array.isArray(v) && v.length > 0 && v.every(b => Number.isInteger(b) && b >= 0 && b <= 255);
const hex = bytes => Buffer.from(bytes).toString('hex');

module.exports = {
  name: 'prepared-payment',
  description: 'noSend then sendWith alone sends exactly the prepared payment; every byte member is a number array',

  async run(walletA, walletB, assert) {
    const { HTTPWalletJSON } = require('@bsv/sdk');
    const payer = new HTTPWalletJSON(E2E_ORIGIN, walletA.client.base, record.fetchAs('wallet-A'));
    const { publicKey } = await walletB.client.getPublicKey([2, '3241645161d8'], `${PREFIX} ${SUFFIX}`, ANYONE_KEY, true);
    const actions = () => sql(walletA, 'SELECT COUNT(*) FROM transactions');
    const word = txid => sql(walletA, `SELECT t.status || '/' || r.status FROM transactions t JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.txid = '${txid}'`);
    const prepare = async () => {
      const made = await walletA.client.createAction([{
        lockingScript: buildP2PKH(publicKey), satoshis: PAY, outputDescription: 'E2E.37 prepared',
      }], 'E2E.37 a prepared payment', { noSend: true });
      const reserved = sql(walletA, `SELECT COUNT(*) FROM outputs o JOIN transactions t ON t.transaction_id = o.spent_by WHERE t.txid = '${made.txid}'`);
      assert(word(made.txid) === 'nosend/nosend' && Number(reserved) > 0,
        `the prepared payment waits with its inputs reserved: ${word(made.txid)}, ${reserved}`);
      return made;
    };
    const send = (txid, acceptDelayedBroadcast) => payer.createAction({
      description: 'Submit prepared HTTP payment', options: { sendWith: [txid], acceptDelayedBroadcast },
    });
    const only = (answer, txid, status, what) => assert(
      JSON.stringify(answer) === JSON.stringify({ sendWithResults: [{ txid, status }] })
      || (Object.keys(answer).join() === 'sendWithResults' && answer.sendWithResults.length === 1
        && answer.sendWithResults[0].txid === txid && answer.sendWithResults[0].status === status),
      `${what}: sendWithResults alone, one ${status}: ${JSON.stringify(answer)}`);
    const takenByB = made => walletB.client.internalizeAction(made.tx, [{
      outputIndex: 0,
      protocol: 'wallet payment',
      paymentRemittance: { derivationPrefix: PREFIX, derivationSuffix: SUFFIX, senderIdentityKey: ANYONE_KEY },
    }], 'E2E.37 paid');

    // 1. The payer's two calls.
    const first = await prepare();
    const count = actions();
    only(await send(first.txid, false), first.txid, 'unproven', 'the bare sendWith');
    assert(word(first.txid).startsWith('unproven/'), `the payment is posted: ${word(first.txid)}`);
    only(await send(first.txid, false), first.txid, 'unproven', 'the same again');
    assert(actions() === count, `nothing was built: ${count} -> ${actions()} actions`);
    await takenByB(first);

    // 2. Delayed, then sent.
    const second = await prepare();
    const count2 = actions();
    only(await send(second.txid, true), second.txid, 'sending', 'the delayed sendWith');
    only(await send(second.txid, false), second.txid, 'unproven', 'then without the delay');
    assert(actions() === count2, `nothing was built: ${count2} -> ${actions()} actions`);
    await takenByB(second);

    // 3. The bytes, door by door.
    const client = walletA.client;
    const key = { protocolID: [2, 'e2e bytes'], keyID: '37', counterparty: 'self' };
    const data = [1, 2, 3];
    const signed = await client.post('createSignature', { ...key, data });
    const mac = await client.post('createHmac', { ...key, data });
    const sealed = await client.post('encrypt', { ...key, plaintext: data });
    const opened = await client.post('decrypt', { ...key, ciphertext: sealed.ciphertext });
    const verifier = await walletB.client.identityKey();
    const linkage = await client.post('revealSpecificKeyLinkage', { ...key, counterparty: verifier, verifier });
    await record.gatesOpen();
    const listed = await client.post('listOutputs', { basket: 'default', include: 'entire transactions' });
    const template = await client.createAction([{
      lockingScript: buildP2PKH(publicKey), satoshis: PAY, outputDescription: 'E2E.37 template',
    }], 'E2E.37 a template', { signAndProcess: false });
    const signable = template.signableTransaction;
    const answered = {
      'createAction tx': first.tx,
      'createAction signableTransaction.tx': signable.tx,
      'createSignature signature': signed.signature,
      'createHmac hmac': mac.hmac,
      'encrypt ciphertext': sealed.ciphertext,
      'decrypt plaintext': opened.plaintext,
      'revealSpecificKeyLinkage encryptedLinkage': linkage.encryptedLinkage,
      'revealSpecificKeyLinkage encryptedLinkageProof': linkage.encryptedLinkageProof,
      'listOutputs BEEF': listed.BEEF,
    };
    const finished = await client.post('signAction', { reference: signable.reference, spends: {}, options: { noSend: true } });
    answered['signAction tx'] = finished.tx;
    await client.abortAction(finished.txid);
    for (const [member, value] of Object.entries(answered)) {
      assert(isBytes(value), `${member} is an array of numbers: ${JSON.stringify(value)?.slice(0, 80)}`);
    }
    assert(JSON.stringify(opened.plaintext) === JSON.stringify(data), 'decrypt gives the bytes back');

    const { signature } = signed;
    const { hmac } = mac;
    const digest = Array(32).fill(7);
    const pay = { outputs: [], description: 'E2E.37 bytes' };
    const asked = [
      ['internalizeAction', 'tx', { ...pay, tx: data }],
      ['createAction', 'inputBEEF', { ...pay, inputBEEF: data }],
      ['createSignature', 'data', { ...key, data }],
      ['createSignature', 'hashToDirectlySign', { ...key, hashToDirectlySign: digest }],
      ['verifySignature', 'data', { ...key, forSelf: true, data, signature }],
      ['verifySignature', 'signature', { ...key, forSelf: true, data, signature }],
      ['createHmac', 'data', { ...key, data }],
      ['verifyHmac', 'data', { ...key, data, hmac }],
      ['verifyHmac', 'hmac', { ...key, data, hmac }],
      ['encrypt', 'plaintext', { ...key, plaintext: data }],
      ['decrypt', 'ciphertext', { ...key, ciphertext: sealed.ciphertext }],
    ];
    for (const [door, member, args] of asked) {
      let refused = null;
      try { await client.post(door, { ...args, [member]: hex(args[member]) }); } catch (e) { refused = e; }
      assert(refused && refused.status === 400 && refused.body.code === 'VALIDATION_ERROR',
        `${door} refuses ${member} as hex text: ${refused && `${refused.status} ${JSON.stringify(refused.body)}`}`);
    }
    // The array is read, then judged: three bytes are no BEEF.
    let judged = null;
    try { await client.post('internalizeAction', { ...pay, tx: data }); } catch (e) { judged = e; }
    assert(judged && !String(judged.message).includes('expected a sequence'), `tx as an array is read: ${judged && judged.message}`);
    console.log(`       ${Object.keys(answered).length} byte members answered as arrays, ${asked.length} refused as hex text`);

    return { txid: first.txid, sats: 2 * PAY, sent: 2, path: 'HTTP (@bsv/sdk)' };
  },
};
