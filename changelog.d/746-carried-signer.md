- **A `createAction` input carried by `inputBEEF` with a bad signer field is
  refused in the wallet library's words (#746).** Naming neither
  `unlockingScript` nor `unlockingScriptLength`, an empty script, a length of 0,
  or a length that is not the script's still answers `400 VALIDATION_ERROR` with
  nothing written. Only the message changes: it names the input by its place
  (`inputs[0]: ...`) or the field, no longer the outpoint. This wallet's own
  copy of the check is gone.
