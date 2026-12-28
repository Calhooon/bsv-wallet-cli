- **No way of giving up a payment frees a coin that an earlier failed payment
  may still spend.** Two of your payments can spend one coin, when the first
  failed on this wallet's books and the second was made later. Aborting the
  second, retiring it, re-checking its coins or releasing its hold put that
  coin back on offer, although a miner may still mine the first, and a payment
  that spends the coin then fails. Now each of these asks first: the coin stays
  with the earlier payment until that one can no longer be mined. An abort that
  must wait for it answers 409 and names the earlier payment (#746).
