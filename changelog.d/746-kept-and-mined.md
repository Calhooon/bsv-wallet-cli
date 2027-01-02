- **A payment that failed in the wallet and was mined all the same is completed by its proof (#746).**
  It reads completed, the coins it spent are spent by it, and its change can be
  spent. That is so for a proof a broadcaster pushes, one the daemon's daily
  look finds for a payment made with `noSend`, and one brought to
  `internalizeAction`, which answered 400 for such a payment and now accepts it.
  - **A service that said it has a payment holds it, whatever it says later.**
    `abortAction` stays refused and no coin of the payment comes back until its
    own proof or another transaction's settles it. `release-held` names that
    service.
  - **A coin named in `createAction`'s `inputs`** whose transaction the wallet
    does not hold the bytes of, with no `inputBEEF`, is refused with 400
    `VALIDATION_ERROR`, naming the transaction. It was 409 `CONFLICT`, and for an
    action to be signed later it left a failed action behind.
  - Built on `bsv-rs` 0.12.4. What you do: nothing.
