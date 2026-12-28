- **The wallet no longer forgets that a miner's service took a payment.** When a
  payment built on a failed one was given up, the record of who had taken the
  failed one could be written over, and a later step then freed its coins
  although it might still be mined. That record is now kept apart first, where
  nothing writes over it, and a payment that was taken stays kept until the
  network decides it (#746).
