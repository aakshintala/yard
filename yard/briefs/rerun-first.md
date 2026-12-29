## Run what failed first

Main is already merged in. Before changing anything, run again only what failed: the named tests, or the lint, compile or scan step the log shows. If it fails, fix it. If it passes, it needs no change. With findings to fix too, go on to them; with none, change nothing and end done: yard runs no full check for a fix that changes nothing when CI covers the rest.
