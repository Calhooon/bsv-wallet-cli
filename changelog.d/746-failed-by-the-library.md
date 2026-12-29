- **A coin of a failed payment, named by a caller, is refused in the wallet
  library's words (#746).** It is still refused before anything is written or
  sent. It was 403 `INPUT_NOT_OFFERED` with `its transaction is failed: never
  offered` everywhere.
  - **Named in `createAction`'s `inputs`:** 409 `CONFLICT`, `Failed ancestor:
    <txid> is failed in this wallet; nothing built on it is assembled or
    broadcast`. This wallet's own change named there is 400 `VALIDATION_ERROR`,
    `must be an unmanaged input`, as it is for any change.
  - **Named by `send --from` or `split --from`:** `mustSpend[0]: output
    <txid>.<vout> is not spendable: its transaction is failed`, or `is spent or
    reserved` where the store has closed the coin; `VALIDATION_ERROR` under
    `--json`.
  - **Of a received payment with no proof, in a call without `allowPending:
    received`:** still 403 `INPUT_NOT_OFFERED` in most cases, but the reason
    listed is now `received, no proof; offered under allowPending: received`.
    Adding the word does not spend the coin: the answer is then one of the
    above.
  - **Kept by another hold of the wallet's** (frozen, spent by another action,
    a creator its tracker reads `rejected` or `conflicted`, and the rest): still
    403 `INPUT_NOT_OFFERED`, with that hold's reason.
  - **A `sendWith` that names a prepared payment built on a failed one**
    answers as before: 403 `INPUT_NOT_OFFERED`, and nothing is sent.
