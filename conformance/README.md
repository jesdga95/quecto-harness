# Conformance suite

Drives the server through its HTTP API against scripted model servers and
compares what it did with the recordings in this folder. The runner is the
`conformance` crate in `server/crates/conformance`. Run from `server`.

```sh
cargo build -p quecto-harness -p conformance
cargo run -p conformance -- check                     # compare the debug server
cargo run -p conformance -- check -server <binary>    # compare another server
cargo run -p conformance -- check tool_ perm_         # only names starting with these
cargo run -p conformance -- check -run 'stop|resend'  # only names matching a pattern
cargo run -p conformance -- record [prefix...]        # rewrite the recordings
cargo run -p conformance -- prove                     # check that changed behaviour is caught
cargo run -p conformance -- -h                        # list the flags
```

The server under test is the `quecto-harness` beside the runner unless `-server`
names another. A positional argument is a name prefix.

Each recording carries a hash of the runner's sources and of `replies`, so after
any change to a scenario or the recorder `check` refuses the old recordings until
`record` has run on that system. `golden/<system>` holds the recordings, and
`record` covers only the system it runs on.

A run that cannot be set up, such as one whose server does not start, is
reported as `ERROR`, never as a difference, and exits with status 2.

`prove` changes what the recorder sees of the server: a reordered key in a model
request, a dropped event, a reworded error and a lost session write. It first
requires the unchanged server to pass, then requires each change to be caught.

`-j` sets how many scenarios run at once, `-count` repeats the run, `-golden`
reads or writes the recordings in another folder and `-out` keeps the recordings
of failed scenarios. Run folders are made under `/tmp`, or `CONFORMANCE_TMP`.

`tables` and `golden/darwin` are also read by the server's unit tests.

A full run takes about 3 minutes on a Mac with `-j 4`.
