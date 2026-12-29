- **Under `serve` the wallet stores a received coin's merkle proof, as under
  `daemon` (#746).** Until now `serve` stored none, so a payment never read
  `completed` and a plain `createAction` that needed the change of a received
  coin was answered 402 `INSUFFICIENT_FUNDS` until `bsv-wallet tick` or `daemon`
  was run. Where `RECEIVED_TAKE` asks for the proof (`nodeCounted`,
  `checkedProof`), a received coin and then its change are spent with no word
  of the caller one to two minutes after the coin's block; at the default
  neither waits for it. `serve`, and
  `serve-fleet` without `--daemon`, now start the wallet library's own header,
  reorg, review and proof tasks after each pass. `daemon` is unchanged.
- `tick` and `tracker-tick` skip their turn, and say so with exit 0
  (`{"skipped": ...}` under `--json`), while a running `serve` or another
  `tick` is at the same tasks of the same wallet. The file that keeps them
  apart is `<wallet>.db.tasks.lock`, beside the wallet's own.
