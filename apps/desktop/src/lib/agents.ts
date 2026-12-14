/** The MCP server as most AI apps take it in their settings. */
export function mcpConfig(path: string, indent?: number): string {
  return JSON.stringify({ mcpServers: { offrecord: { command: path } } }, null, indent);
}

/**
 * A task for an AI app we have no button for: add Offrecord to itself. Its
 * agent knows, or can look up, where the app keeps MCP servers and in what
 * format; we only know the server.
 *
 * "Already installed" keeps the agent from looking for a package with this
 * name and running someone else's code. "For all projects", because many
 * command line tools add a server to the current folder only. The tool gives
 * it something to check the connection with.
 */
export function setupPrompt(path: string): string {
  return `Add the Offrecord MCP server to this app, so you can search, read and tag my meetings.

The server is already installed on this computer, so don't download anything:
- name: offrecord
- type: stdio
- command: ${path}
- no arguments or environment variables
- it reads my meetings and changes nothing but their tags, with tools such as list_recordings

Use this app's own way to add MCP servers: its command or its settings file. If you're not sure about the place or the format, check the app's documentation. Many apps take this:

${mcpConfig(path)}

Add it for all projects, not only this one, and keep the servers and settings that are already there.

Then tell me whether to restart the app and how to check that it works. If you can't change the settings, give me the steps. If this app can't run local MCP servers, say so.`;
}
