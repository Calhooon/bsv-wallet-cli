- **A payment that lost to another one no longer frees a coin that an earlier
  payment of yours may still spend.** When the transaction that beat it was deep
  enough, its hold ended and its other coins came back, one that an earlier
  failed payment spends among them. That coin now stays with the earlier
  payment, both when the hold ends and when the coin is checked again (#746).
