- **`createAction` answers for an input this wallet does not hold in the wallet
  library's words (#746).** Still `400 VALIDATION_ERROR` with nothing written or
  sent, and the same words whoever the coin belongs to; the message was
  `Invalid argument: inputs names <txid>.<vout>, which is not a coin this wallet
  could spend: not a coin of this wallet`.
  - **No `inputBEEF`:** `Validation error: inputs[<n>]: output <txid>:<vout> not
    found in storage. Provide input_beef for external inputs.`
  - **An `inputBEEF` without its transaction:** `... not found in storage or
    input_beef`; one that has only the transaction's id: `... transaction <txid>
    found in BEEF but has no parsed data`; one that does not parse: `Invalid BEEF
    at byte <n>: ...`.
  - **Named beside a coin this wallet holds back:** the answer is now
    `403 INPUT_NOT_OFFERED` with that coin in `held`, whichever is named first.
    Beside an own coin the library refuses, the first named answers.
