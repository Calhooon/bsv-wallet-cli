- **Two tasks that write one tracker row keep each other's writes.** The
  daemon's pass, a chain event's delivery, the door that takes a payment in and
  the record of a competitor's proof each load a payment's row and store it a
  moment later, at the same time as one another. The later store wrote over the
  earlier: a proof the pass had just checked, or a word just heard, could be
  lost until it was asked for again. The later store now reads the row again
  inside its own write and joins the two. No answer and no stored form changes
  (#847).
