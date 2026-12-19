## Ending without the job's environment

This session does not get the job's environment, so `yard job end` and `yard slot run` cannot find the job or its token by itself. The last sections of this prompt, "Ending this job" and "Building in a slot", give what they need and the two commands to use.

End the job with the command in "Ending this job", with the outcome and the form "How to end" gives: the form goes on the lines after it, then a line `EOF`. yard reads the token from the file: do not print or copy it.

Where you are told to run a command through `yard slot run -- <command>`, run the command in "Building in a slot" instead, from inside this job's worktree, with the command and its arguments in place of `<command>`.

## Ending this job

What the commands below need:

{{facts}}

End the job with this command:

```
{{command}}
<the form>
EOF
```

## Building in a slot

Build with this command:

```
{{build}}
```
