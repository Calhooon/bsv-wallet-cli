- **Under `serve` the proof gate waits a full minute between its two looks at the
  tip, however long a pass ran (#746).** The minute was counted from when a look
  was due, so after a slow pass two looks could come seconds apart. It now runs
  from the end of the last look, as the ten minutes of the review of the stored
  proofs do from the end of the last review, and the next pass of `serve`, and of
  `serve-fleet` without `--daemon`, is due one interval after the last one ended.
- A skipped `tick` or `tracker-tick` says that the other process runs the wallet
  library's tasks or a tracker pass. The exit code is still 0.
