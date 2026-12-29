- **`send --from` and `split --from` refuse a coin they cannot spend in the
  wallet library's words (#746).** Such a coin is still refused before anything
  is written or sent; the words change, and for some the code under `--json`.
  - **Named twice:** `mustSpend[1]: output <id> is named twice`, where `<id>` is
    the coin's number in this wallet's store, not its `txid:vout`.
  - **Not this wallet's change, or kept in a named basket:** `mustSpend[0]:
    output <txid>.<vout> is not wallet-managed change`. Both are still
    `VALIDATION_ERROR` under `--json`.
  - **Spent or reserved by another action, or made by this wallet's own `noSend`
    transaction:** the coin is listed with the reason (`spent by <txid>
    (unproven)`), and `--json` prints `INPUT_NOT_OFFERED` with the `held` list,
    where it printed `VALIDATION_ERROR`.
  - **Made by its own `sending` or `unprocessed` transaction:** `mustSpend[0]:
    output <txid>.<vout> is not spendable: its transaction is <status>`, still
    `VALIDATION_ERROR`.
  - **`split --from`** reads its size first: a coin of 500 satoshis or less
    answers `Balance too low to split`, whatever else is wrong with it.
  - **Under `--json`**, `send`, `split`, `drain` and `gift-send` print any
    refusal of the library's that names a bad argument as `{"code":
    "VALIDATION_ERROR", "message"}` on stdout, exit 1; it was text on stderr.
