- **A coin the wallet has marked not spendable is refused in the wallet
  library's words when it is named, and is still told when funds are short
  (#746).** It is
  a coin `reconcile-outputs` or `cleanup-abandoned` turned off, or one whose
  payment no broadcaster took. It is still never spent, and a refused call
  still writes and sends nothing.
  - **A payment it alone could cover:** the same answer, 402
    `INSUFFICIENT_FUNDS` with `offeredSatoshis` 0 and the coin in `held[]` and
    the message, `lost: the store marks it not spendable`, now after the other
    coins held back. Where the spend guard made the mark, because no broadcaster
    took the coin's payment, the reason goes on: `; the spend guard holds it: no
    status source holds its transaction yet`.
  - **Named in `createAction`'s `inputs`:** 400 `VALIDATION_ERROR`, `output
    <txid>:<vout> appears to have been spent (spendable=false)`. It was 403
    `INPUT_NOT_OFFERED`. This wallet's own change named there is refused as any
    change is, `must be an unmanaged input`.
  - **Named by `send --from` or `split --from`:** `mustSpend[0]: output
    <txid>.<vout> is spent or reserved`; `VALIDATION_ERROR` under `--json`.
  - **Kept by another hold of the wallet's** (frozen, a received payment with no
    proof in a call without `allowPending: received`, and the rest): still 403
    `INPUT_NOT_OFFERED`, with that hold's reason.
  - **A scoped `allowPending` that names it, or a `sendWith` of a prepared
    payment that spends it:** as before.
