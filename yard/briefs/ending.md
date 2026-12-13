## Ending this job

This session does not get the job's environment, so `yard job end` and `yard slot run` cannot find the job or its token by itself. These are what they need:

{{facts}}

End the job with this command, with the outcome and the form "How to end" gives: the form goes on the lines after it, then a line `EOF`. yard reads the token from the file: do not print or copy it.

```
{{command}}
<the form>
EOF
```

## Building in a slot

Where you are told to run a command through `yard slot run -- <command>`, run it with this command instead, from inside this job's worktree, with the command and its arguments in place of `<command>`:

```
{{build}}
```
