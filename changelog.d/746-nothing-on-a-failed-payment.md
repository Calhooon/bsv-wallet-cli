- **Nothing is built on a payment that failed (#746).** A spend that would
  stand on one is refused by name, and the wallet pays from its other coins
  where they cover the amount. Nothing is written and no coin is held by the
  refusal.
  - **An unsigned action whose coin's payment failed before it was signed:**
    `signAction` with `noSend` answers 409 `CONFLICT`, `Failed ancestor: <txid>
    is failed in this wallet; nothing built on it is assembled or broadcast`,
    as `signAction` without it did. It answered 200 with the signed bytes.
  - **`createAction`, `send`, `split`, `drain` and a `sendWith`:** the same
    answers as before.
  - **The review that ends what was built on a failed payment** also ends an
    action over one whose own sending record is gone. An action over a payment
    that may still come back is left as it is, and `abortAction` frees its coins.
