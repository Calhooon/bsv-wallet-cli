- **A coin is never offered while a payment that may still be mined spends it,
  whatever turned it on.** The wallet now asks this of its whole store before
  every spend and after every step that can give a coin back, and not only in
  each step for itself: a coin that another step, or another process, put on
  offer while an earlier payment of yours may still go through is taken off
  again and stays with that payment until it ends. A coin that an earlier
  version had already given back when you upgrade stays yours to spend (#746).
