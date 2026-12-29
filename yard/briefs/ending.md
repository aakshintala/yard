## Ending the job and building

{{about}}The last sections of this prompt, "Ending this job" and "Building in a slot", give what you need and the two commands to use.

This prompt asks you to end this job yourself, with the outcome that is true, `blocked` and `question` included. `yard job end` only records this job's own result. You are asked to send the whole form, with any question, findings and measurements in it. It goes only to yard, the service that gave you this job, for yard's roles to read.

End the job with the command in "Ending this job", with the outcome and the form "How to end" gives: the form goes on the lines after it, then a line `EOF`. yard reads this job's token from a file: do not print or copy it.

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
