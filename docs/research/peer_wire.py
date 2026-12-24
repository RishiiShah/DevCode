"""Shared tool schema mapping for disconnected peer probes."""
import shlex


def _declared_tools(body):
    """Collect tool name -> parameter schema across Chat, Anthropic, Responses and Gemini."""
    found = {}

    def add_tool(tool):
        if not isinstance(tool, dict):
            return
        fn = tool.get("function")
        if isinstance(fn, dict):
            if isinstance(fn.get("name"), str):
                found[fn["name"]] = fn.get("parameters") or fn.get("input_schema") or {}
            return
        decls = tool.get("functionDeclarations")
        if isinstance(decls, list):
            for decl in decls:
                add_tool(decl)
            return
        if isinstance(tool.get("name"), str):
            schema = (
                tool.get("parameters")
                or tool.get("input_schema")
                or tool.get("parametersJsonSchema")
                or {}
            )
            found[tool["name"]] = schema

    for key in ("tools", "functions"):
        src = body.get(key)
        if isinstance(src, list):
            for tool in src:
                add_tool(tool)
    return found


_TOOL_CANDIDATES = {
    "read": ["read_file", "read", "Read", "view_file", "readFile"],
    "edit": [
        "edit_file",
        "Edit",
        "edit",
        "replace",
        "str_replace_editor",
        "replace_in_file",
    ],
    "write": ["write_file", "Write", "write", "create_file"],
    "scope": ["declare_scope"],
    "shell": [
        "run_command",
        "Bash",
        "bash",
        "shell",
        "Shell",
        "run_shell_command",
        "execute_command",
        "exec_command",
    ],
}


def _select_tool(declared, kind):
    by_lower = {name.lower(): name for name in declared}
    for candidate in _TOOL_CANDIDATES[kind]:
        if candidate in declared:
            return candidate
        if candidate.lower() in by_lower:
            return by_lower[candidate.lower()]
    return None


def _match_schema_prop(prop):
    lp = prop.lower()
    if lp in ("path", "file_path", "filepath", "file") or lp.endswith("path"):
        return "path"
    if lp in ("old_string", "old_str", "oldtext", "old_text") or "old" in lp:
        return "old"
    if lp in ("new_string", "new_str", "newtext", "new_text") or "new" in lp:
        return "new"
    if lp in ("content", "contents", "text"):
        return "content"
    if lp in ("command", "cmd"):
        return "command"
    if lp == "instruction":
        return "instruction"
    if lp == "files":
        return "files"
    if lp == "reason":
        return "reason"
    return None


def _fill_props(props, values):
    args = {}
    for prop, schema in props.items():
        key = _match_schema_prop(prop)
        if key == "instruction":
            args[prop] = values.get("instruction") or "Apply the requested change"
        elif key == "files":
            args[prop] = values.get("files", [])
        elif key == "reason":
            args[prop] = values.get("reason") or "Apply the requested change"
        elif key in values and key not in args.values():
            args[prop] = values[key]
        elif isinstance(schema, dict) and schema.get("type") == "array":
            item_props = (schema.get("items") or {}).get("properties")
            if isinstance(item_props, dict) and "old" in values and "new" in values:
                filled = _fill_props(item_props, values)
                if filled:
                    args[prop] = [filled]
    return args


def _schema_args(schema, values):
    props = schema.get("properties") if isinstance(schema, dict) else None
    if not isinstance(props, dict):
        return {}
    return _fill_props(props, values)


def _shell_command(kind, values):
    if kind == "read":
        return "cat " + shlex.quote(values["path"])
    if kind == "edit":
        code = (
            "from pathlib import Path; "
            f"p=Path({values['path']!r}); "
            f"p.write_text(p.read_text().replace({values['old']!r}, {values['new']!r}))"
        )
        return "python3 -c " + shlex.quote(code)
    if kind == "write":
        code = (
            "from pathlib import Path; "
            f"Path({values['path']!r}).write_text({values['content']!r})"
        )
        return "python3 -c " + shlex.quote(code)
    return values["command"]


def _tool_call_for(body, path, kind, values):
    declared = _declared_tools(body)
    original_kind = kind
    name = _select_tool(declared, kind)
    if kind == "edit" and name is None:
        write_name = _select_tool(declared, "write")
        if write_name is not None:
            kind = "write"
            name = write_name
    if name is None and original_kind in ("read", "edit", "write"):
        shell_name = _select_tool(declared, "shell")
        if shell_name is not None:
            command = _shell_command(original_kind, values)
            args = _schema_args(declared.get(shell_name) or {}, {"command": command})
            if args:
                return shell_name, args
    if name is not None:
        args = _schema_args(declared.get(name) or {}, values)
        if args:
            return name, args
    # Fallbacks for harnesses whose tool list is omitted from the wire request.
    if path.endswith("/responses"):
        if kind == "read":
            return "read_file", {"path": values["path"]}
        if kind == "edit":
            return "edit_file", {
                "path": values["path"],
                "old_string": values["old"],
                "new_string": values["new"],
            }
        if kind == "write":
            return "write_file", {"path": values["path"], "content": values["content"]}
        return "shell", {"command": values["command"].split()}
    if path.endswith("/messages"):
        if kind == "read":
            return "Read", {"file_path": values["path"]}
        if kind == "edit":
            return "Edit", {
                "file_path": values["path"],
                "old_string": values["old"],
                "new_string": values["new"],
            }
        if kind == "write":
            return "Write", {"file_path": values["path"], "content": values["content"]}
        return "Bash", {"command": values["command"]}
    if "generatecontent" in path.lower():
        if kind == "read":
            return "read_file", {"file_path": values["path"]}
        if kind == "edit":
            return "replace", {
                "file_path": values["path"],
                "old_string": values["old"],
                "new_string": values["new"],
            }
        if kind == "write":
            return "write_file", {"file_path": values["path"], "content": values["content"]}
        return "run_shell_command", {"command": values["command"]}
    if kind == "read":
        tc_name = "read" if "read" in declared else "read_file"
        return tc_name, {"path": values["path"]}
    if kind == "edit":
        return "edit_file", {
            "path": values["path"],
            "old_string": values["old"],
            "new_string": values["new"],
        }
    if kind == "write":
        return "write_file", {"path": values["path"], "content": values["content"]}
    return "run_command", {"command": values["command"]}
