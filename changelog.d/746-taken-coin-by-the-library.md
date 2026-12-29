- **A coin you name that another action of this wallet spends or has reserved is
  refused in the wallet library's words (#746).** It is still refused before
  anything is written; the status, the code and the message change.
  - **In `createAction`'s `inputs`**, a coin a sent payment spends, or spent
    until a refused one was retired, answers 400
    with `code` 5, and names that payment under
    `reviewActionResults[0].competingTxs`, its BEEF beside it. A coin an
    unsigned action has reserved answers 400 `VALIDATION_ERROR`, `The inputs[0]
    parameter must be spendable output. ...`. Both were 403 `INPUT_NOT_OFFERED`
    with a `held` list.
  - **A coin that a payment prepared with `noSend` spends** still answers 403
    `INPUT_NOT_OFFERED`, as before.
  - **By `send --from` and `split --from`**, a coin named twice, spent, reserved
    or not wallet-managed change is refused as `mustSpend[0]: output
    <txid>.<vout> is spent or reserved`, `is not wallet-managed change`, or
    `mustSpend[1]: output <id> is named twice` (its id in this wallet's store,
    not its outpoint). `--json` still prints `VALIDATION_ERROR`. A coin of a
    failed transaction, or one a `noSend` payment spends, now answers
    `INPUT_NOT_OFFERED` with the `held` list.
  - Where the coin is held for its own payment too (not proven yet, or dead),
    that reason is the one told.
