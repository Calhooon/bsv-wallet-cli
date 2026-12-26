/**
 * The differential recording (bsv-wallet-cli #70): `DIFF_RECORD=<file>`.
 *
 * Under the variable the harness writes one JSON line per event to the file:
 * every HTTP call a `WalletClient` makes (its seat, method, path, request
 * body, status, response body) and every CLI command a scenario runs through
 * `execSync` (its seat, argv, exit code, stdout, stderr), each with the phase
 * it ran in (`setup`, a scenario's name, `sweep`) and a sequence number taken
 * when the call starts, so concurrent calls keep their order of issue. At the
 * end of each phase of a hermetic run, a `stub` event holds the calls the
 * stub answered in it, by provider and route with its status (the explorer
 * ladder's side: which rung was asked, how often). The
 * wallets' directories and ports are written once, as `wallet` events, so
 * tools/differential can name them by seat. Unset, nothing is recorded and
 * nothing is wrapped.
 *
 * Three more kinds serve the reading of a base that is older than the suite
 * (#802): a `scenario` event is each scenario's result, with its error; an
 * `mcp` event is the tool names an MCP server's own `tools/list` answered,
 * beside those the scenario needs; and `DIFF_LEAVE_OUT` (a JSON array of
 * scenario names, refused without DIFF_RECORD) names the scenarios
 * tools/differential leaves out of a pair because the base cannot run them.
 *
 * `DIFF_ROOT_KEYS=<A>,<B>,<C>,<funder>,<D>` (hex) gives the fresh wallets the
 * same keys in two runs; setup.js passes a seat's key to `init --key`. It is
 * refused outside `E2E_HERMETIC=1`: a known key must never hold mainnet sats.
 * Under it a wallet whose seat has no key is refused by name: one that drew
 * its own would differ at every run (#797, the browser gate's wallet D).
 * The recording never holds a key: every line written, the argv included
 * (`--key <root-key:A>`), has each key replaced by its seat's name, and so
 * has the error a failed command throws.
 *
 * Require this module before ./setup and the scenarios: `install()` replaces
 * `child_process.execSync`, which they take by destructuring at load.
 */

const childProcess = require('child_process');
const fs = require('fs');
const { createHash } = require('crypto');
let commandSeed = 0;

const FILE = process.env.DIFF_RECORD || '';
const enabled = FILE !== '';

/**
 * Under DIFF_RECORD a served wallet's own pass (every 60 s) waits an hour,
 * past any run's end: its calls to the stub would be counted in whichever
 * phase the clock put them, which moves with the machine's speed (#797, the
 * sweep's tip reads on CI). The scenarios' own `tick` and
 * `reconcile-broadcasts` are recorded, and the plain run keeps its passes.
 */
if (enabled) process.env.BROADCAST_RECONCILE_INTERVAL_SECS = '3600';

/**
 * A wallet's seat from its harness name (`wallet-A`, `funder`). The browser
 * gate's scenes each start a fresh wallet D, named for its scene
 * (`wallet-D-no-origin`): one seat, one key.
 */
function seatOf(name) {
  const m = /^wallet-([A-Z])(?:-|$)/.exec(name || '');
  if (m) return m[1];
  return name || 'unknown';
}

const SEATS = ['A', 'B', 'C', 'funder', 'D'];

/** The seat's key from DIFF_ROOT_KEYS, or null when the variable is unset. */
function rootKeyFor(name) {
  const raw = process.env.DIFF_ROOT_KEYS;
  if (raw === undefined || raw === '') return null;
  if (process.env.E2E_HERMETIC !== '1') {
    throw new Error('DIFF_ROOT_KEYS is set outside E2E_HERMETIC=1: a known key never holds mainnet sats; unset it or run hermetic');
  }
  const keys = raw.split(',').map(k => k.trim());
  if (keys.length !== SEATS.length || !keys.every(k => /^[0-9a-f]{64}$/.test(k))) {
    throw new Error(`DIFF_ROOT_KEYS must be ${SEATS.length} 64-digit lowercase hex keys, comma separated (seats ${SEATS.join(', ')})`);
  }
  const i = SEATS.indexOf(seatOf(name));
  if (i < 0) throw new Error(`${name}: its seat has no key in DIFF_ROOT_KEYS; add it to SEATS (tests/e2e/lib/record.js) and to KEY_SEATS (tools/differential)`);
  return keys[i];
}

// Refused at load, before any wallet starts, as well as at each seat's init.
if (process.env.DIFF_ROOT_KEYS) rootKeyFor('wallet-A');

// Each key of DIFF_ROOT_KEYS and its seat's name, `<root-key:A>`.
const KEY_NAMES = (process.env.DIFF_ROOT_KEYS || '').split(',').map(k => k.trim())
  .map((k, i) => [k, `<root-key:${SEATS[i]}>`]).filter(([k]) => k !== '');

/** The text with every root key replaced by its seat's name. */
function redact(text) {
  for (const [key, name] of KEY_NAMES) text = text.split(key).join(name);
  return text;
}

let phase = 'setup';
let seq = 0;
const dirs = new Map(); // wallet directory -> seat

function setPhase(name) { phase = name; }

function write(event) {
  if (!enabled) return;
  fs.appendFileSync(FILE, redact(JSON.stringify(event)) + '\n');
}

/** A wallet directory setup.js made, so its commands are named by seat. */
function walletDir(name, dir) {
  if (enabled) dirs.set(dir, seatOf(name));
}

/** A wallet started by setup.js: its directory, port and identity, by seat. */
function wallet(name, { dir, port, identityKey }) {
  if (!enabled) return;
  write({ kind: 'wallet', seq: seq++, phase, seat: seatOf(name), dir, port, identityKey });
}

/**
 * The calls the hermetic stub answered since the last read, by provider and
 * `route status` (the stub's own generalized keys), written as the ending
 * phase's `stub` event. Call it before each setPhase and once after the
 * sweep. A failed read is written as the event's error, never skipped.
 */
let stubSeen = {};
let wallSeen = {};
async function stubCalls(stub) {
  if (!enabled || !stub) return;
  const event = { kind: 'stub', seq: seq++, phase };
  try {
    const stats = await stub.stats();
    const now = stats.calls || {};
    const calls = {};
    for (const [provider, routes] of Object.entries(now)) {
      for (const [route, n] of Object.entries(routes)) {
        const d = n - ((stubSeen[provider] || {})[route] || 0);
        if (d !== 0) (calls[provider] ||= {})[route] = d;
      }
    }
    stubSeen = JSON.parse(JSON.stringify(now));
    const walled = {};
    for (const [target, n] of Object.entries(stats.leaks || {})) {
      const delta = n - (wallSeen[target] || 0);
      if (delta !== 0) walled[target] = delta;
    }
    wallSeen = { ...stats.leaks };
    write({ ...event, calls, walled });
  } catch (e) {
    write({ ...event, error: e.message || String(e) });
  }
}

/**
 * Under DIFF_RECORD the harness's calls run one at a time, in the order the
 * scenarios issue them: `serial(fn)` waits for the call before it. Calls a
 * scenario fires together (scenario 10's five sends) otherwise reach the
 * wallet's spending lock in the scheduler's order, and every coin graph after
 * them inherits that order, so two runs of one binary would differ for no
 * reason in the binary. The race itself is the plain run's to test.
 */
let queue = Promise.resolve();
function serial(fn) {
  if (!enabled) return fn();
  const run = queue.then(fn, fn);
  queue = run.catch(() => {});
  return run;
}

/**
 * Under DIFF_RECORD, wait until the wallets' explorer gates are open again.
 * The toolbox lets three calls through to WhatsOnChain in any 1.1 s, and a
 * BEEF walk has 1 s for all the proofs it asks for: right after a few posts,
 * how many it gets to ask was the machine's speed (one or two at scenario
 * 37's `listOutputs`, #802). From open gates it is the same at every run.
 */
async function gatesOpen() {
  if (enabled) await new Promise(r => setTimeout(r, 1_500));
}

/**
 * Take a sequence number at the call's start; the returned function writes
 * the call when it ends. An answer without a response (refused connection,
 * timeout) is written with `status: null` and the error's message.
 */
function httpStart(name, method, path, body) {
  if (!enabled) return () => {};
  const event = { kind: 'http', seq: seq++, phase, seat: seatOf(name), method, path, request: body === undefined ? null : body };
  return (status, text, error) => {
    let response = text;
    try { response = text ? JSON.parse(text) : null; } catch { /* kept as text */ }
    write({ ...event, status, response, ...(error ? { error: error.message || String(error) } : {}) });
  };
}

/**
 * A `fetch` whose calls are recorded as `name`'s, for a client that is not
 * ours (`@bsv/sdk`'s HTTPWalletJSON takes one). The answer is read once here
 * and handed on whole.
 */
function fetchAs(name) {
  if (!enabled) return fetch;
  return (url, init = {}) => serial(async () => {
    let body;
    try { body = init.body === undefined ? undefined : JSON.parse(init.body); } catch { body = String(init.body); }
    const done = httpStart(name, init.method || 'GET', new URL(url).pathname, body);
    let resp, text;
    try {
      resp = await fetch(url, init);
      text = await resp.text();
    } catch (e) { done(resp ? resp.status : null, null, e); throw e; }
    done(resp.status, text);
    return new Response(text || null, { status: resp.status, statusText: resp.statusText, headers: resp.headers });
  });
}

/** A scenario's result, in its own phase: PASS or FAIL and the failure's words. */
function scenario(status, error) {
  write({ kind: 'scenario', seq: seq++, phase, status, ...(error === undefined ? {} : { error }) });
}

/** The tools an MCP server lists itself, and those the scenario needs of it. */
function mcpTools(listed, needs) {
  write({ kind: 'mcp', seq: seq++, phase, listed: [...listed].sort(), needs: [...needs].sort() });
}

/** The scenarios DIFF_LEAVE_OUT names, each one of `names`; [] when unset. */
function leftOut(names) {
  const raw = process.env.DIFF_LEAVE_OUT;
  if (raw === undefined || raw === '') return [];
  if (!enabled) throw new Error('DIFF_LEAVE_OUT is set without DIFF_RECORD: only tools/differential leaves a scenario out');
  const out = JSON.parse(raw);
  const strange = out.filter(n => !names.includes(n));
  if (strange.length > 0) throw new Error(`DIFF_LEAVE_OUT names no scenario of the suite: ${strange.join(', ')}`);
  return out;
}

/** The seat of a shell command `cd "<dir>" && ...`, by the directories seen. */
function seatOfCommand(cmd, cwd) {
  for (const [dir, seat] of dirs) {
    if ((cwd && cwd === dir) || cmd.includes(`"${dir}"`)) return seat;
  }
  return 'none';
}

/**
 * execSync with the command recorded. It runs the command as execSync does
 * (a shell, the caller's cwd, env, input and timeout) through spawnSync so
 * stderr is read as well as stdout; stderr still reaches the parent's stderr
 * when the caller did not pipe it, and a failure throws the error execSync
 * throws (status, signal, stdout, stderr), so a scenario sees no difference.
 * Commands that do not run the wallet binary pass straight through.
 */
function install(bin) {
  const hermetic = process.env.E2E_HERMETIC === '1';
  if (!enabled && !hermetic) return;
  const real = childProcess.execSync;
  childProcess.execSync = function recordedExecSync(cmd, opts = {}) {
    if (typeof cmd !== 'string' || !cmd.includes(bin)) return real.call(this, cmd, opts);
    // Each CLI invocation opens a fresh RNG stream over the same store.
    // Repeat the sequence across runs, never reset it to the server's seed.
    if (hermetic && process.env.E2E_RNG_SEED) {
      const seed = createHash('sha256').update(process.env.E2E_RNG_SEED)
        .update(`cli:${++commandSeed}`).digest('hex');
      opts = { ...opts, env: { ...process.env, ...opts.env, E2E_RNG_SEED: seed } };
    }
    if (!enabled) return real.call(this, cmd, opts);
    const event = { kind: 'cli', seq: seq++, phase, seat: seatOfCommand(cmd, opts.cwd), argv: argvOf(redact(cmd), bin) };
    const stdio = normStdio(opts.stdio);
    const r = childProcess.spawnSync(cmd, {
      cwd: opts.cwd, env: opts.env, input: opts.input, timeout: opts.timeout,
      killSignal: opts.killSignal, maxBuffer: opts.maxBuffer ?? 1024 * 1024 * 1024,
      shell: opts.shell || true, windowsHide: opts.windowsHide,
      stdio: [stdio[0], 'pipe', 'pipe'],
    });
    const out = r.stdout || Buffer.alloc(0);
    const err = r.stderr || Buffer.alloc(0);
    write({ ...event, exit: r.status, signal: r.signal, stdout: out.toString('utf-8'), stderr: err.toString('utf-8'), ...(r.error ? { error: r.error.message } : {}) });
    if (stdio[2] === 'inherit') process.stderr.write(err);
    if (stdio[1] === 'inherit') process.stdout.write(out);
    const enc = opts.encoding && opts.encoding !== 'buffer' ? opts.encoding : null;
    const as = (b) => (enc ? b.toString(enc) : b);
    if (r.error) {
      r.error.message = redact(r.error.message);
      r.error.stdout = as(out); r.error.stderr = as(err);
      throw r.error;
    }
    if (r.status !== 0) {
      const e = new Error(redact(`Command failed: ${cmd}\n${err.toString('utf-8')}`));
      Object.assign(e, { status: r.status, signal: r.signal, pid: r.pid, stdout: as(out), stderr: as(err), output: [null, as(out), as(err)] });
      throw e;
    }
    return stdio[1] === 'inherit' ? null : as(out);
  };
}

/**
 * The wallet binary run without a shell (`spawnSync(bin, args)`) and
 * recorded as execSync's commands are: its exit status, stdout and stderr as
 * text. Under `poll` nothing is written until the caller calls the answer's
 * `keep()`: how often a scene asks before the wallet has settled is the
 * scheduler's, the answer it settles on is the wallet's. `log: false` leaves
 * the command's stderr out of the recording, and says so in its place.
 */
function command(bin, args, { cwd, env, poll = false, log = true } = {}) {
  const event = { kind: 'cli', seq: seq++, phase, seat: seatOfCommand('', cwd), argv: args };
  const r = childProcess.spawnSync(bin, args, { cwd, env, encoding: 'utf-8', stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 1024 * 1024 * 1024 });
  const answer = { status: r.status, stdout: r.stdout || '', stderr: r.stderr || '' };
  const keep = () => write({ ...event, exit: r.status, signal: r.signal, stdout: answer.stdout, stderr: log ? answer.stderr : '<not recorded>', ...(r.error ? { error: r.error.message } : {}) });
  if (!poll) keep();
  if (r.error) throw r.error;
  return { ...answer, keep };
}

/** `command`, throwing on a non-zero exit as execFileSync does; the answer when it is 0. */
function commandOk(bin, args, opts) {
  const r = command(bin, args, opts);
  if (r.status !== 0) {
    throw Object.assign(new Error(redact(`Command failed: ${bin} ${args.join(' ')}\n${r.stderr}`)), { status: r.status, stdout: r.stdout, stderr: r.stderr });
  }
  return r;
}

/** execSync's stdio: unset pipes stdout and sends stderr to the parent's. */
function normStdio(stdio) {
  if (stdio === undefined) return ['pipe', 'pipe', 'inherit'];
  if (typeof stdio === 'string') return [stdio, stdio, stdio];
  return [stdio[0] ?? 'pipe', stdio[1] ?? 'pipe', stdio[2] ?? 'pipe'];
}

/**
 * The wallet binary's arguments from a `cd "<dir>" && "<bin>" args...`
 * command: the words after the binary, split as the shell splits them for
 * the double-quoted and plain words the scenarios write. The caller passes
 * the command redacted, so `init --key` is written `--key <root-key:SEAT>`.
 */
function argvOf(cmd, bin) {
  const at = cmd.indexOf(bin);
  let rest = cmd.slice(at + bin.length);
  if (rest.startsWith('"')) rest = rest.slice(1);
  const words = [];
  const re = /"((?:[^"\\]|\\.)*)"|'([^']*)'|(\S+)/g;
  let m;
  while ((m = re.exec(rest)) !== null) {
    words.push(m[1] !== undefined ? m[1].replace(/\\(.)/g, '$1') : m[2] !== undefined ? m[2] : m[3]);
  }
  return words;
}

module.exports = { enabled, install, setPhase, walletDir, wallet, serial, gatesOpen, httpStart, fetchAs, scenario, mcpTools, leftOut, command, commandOk, stubCalls, rootKeyFor, seatOf, redact };
