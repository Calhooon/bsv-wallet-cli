- **Two tasks that write one tracker row keep each other's writes.** The spend
  guard, the pass, a broadcaster's word and a chain event each load a payment's
  row, ask the network and store it, at the same time as one another. The later
  store wrote over the earlier: a proof the pass had just checked, or a word
  just heard, could be lost until it was asked for again. The later store now
  reads the row again inside its own write and joins the two. No answer and no
  stored form changes (#847).
