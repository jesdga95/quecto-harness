/** The names of the harness's own tools, as tool calls and permission
    requests carry them. A name from an MCP server is not one of these. */
export enum Tool {
  Read = "read",
  ReadImage = "read_image",
  Grep = "grep",
  WebSearch = "web_search",
  Write = "write",
  Edit = "edit",
  Remember = "remember",
  Schedule = "schedule",
  TodoWrite = "todo_write",
  AskUserQuestion = "ask_user_question",
  WritePlan = "write_plan",
  ExitPlanMode = "exit_plan_mode",
  Subagent = "subagent",
  SendMessage = "send_message",
  Bash = "bash",
  Processes = "processes",
}
