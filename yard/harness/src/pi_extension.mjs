// yard's extension for a role on Pi (docs/design/harness.md, "What a role
// needs from its tool"). Pi has no permission system: this blocks the calls
// named below and puts the role's state back after a compaction. It is not a
// reviewer; the role's account and access rules are the boundary.

// Each named call: what it is, and how a shell command shows it. A command
// starts at the line's start or after a separator.
const START = String.raw`(?:^|[;&|({\n\`]|\$\()\s*(?:\S+=\S*\s+)*`;
const named = [
  ["running as another user", new RegExp(START + String.raw`(?:sudo|su|doas)(?=\s|$)`)],
  ["a forced recursive delete", new RegExp(START + String.raw`rm(?=[^;&|\n]*\s(?:-[a-zA-Z]*[rR]|--recursive))(?=[^;&|\n]*\s(?:-[a-zA-Z]*f|--force))`)],
  ["a forced push", new RegExp(START + String.raw`git\b[^;&|\n]*\spush\b[^;&|\n]*\s(?:-f\b|--force|\+\S)`)],
];

export function refusal(event) {
  if (event.toolName !== "bash") return undefined;
  const command = event.input.command;
  if (typeof command !== "string") throw new Error("a bash call with no command");
  const found = named.find(([, shows]) => shows.test(command));
  return found && `denied by yard's extension: ${found[0]}`;
}

export default function (pi) {
  // A call is blocked too when the check itself fails.
  pi.on("tool_call", (event) => {
    try {
      const reason = refusal(event);
      return reason ? { block: true, reason } : undefined;
    } catch (error) {
      return { block: true, reason: `denied by yard's extension, which failed: ${error?.message}` };
    }
  });

  const yard = async (verb) => {
    const out = await pi.exec("yard", ["activation", verb]);
    if (out.code !== 0) throw new Error(`yard activation ${verb}: ${out.stderr}`);
    return out.stdout;
  };
  let note = "";
  pi.on("session_before_compact", async () => {
    note = await yard("compact-note");
  });
  // `restore` prints the brief and records the compaction.
  pi.on("session_compact", async () => {
    const brief = await yard("restore");
    pi.sendMessage(
      { customType: "yard-restore", content: `${note}\n${brief}`, display: true },
      { deliverAs: "steer" },
    );
  });
}
