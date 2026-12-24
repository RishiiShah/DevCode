"""Wire formats for disconnected production CLI providers."""
import json

from peer_wire import _declared_tools, _shell_command, _tool_call_for, _select_tool, _schema_args


def tool_calls(body, path, operations):
    declared = _declared_tools(body)
    calls = []
    for op in operations:
        kind, values = op["kind"], op["values"]
        malformed = kind == "malformed"
        if malformed:
            kind = "read"
        # Some CLIs expose only a shell for file operations.
        if kind in ("read", "write") and not _select_tool(declared, kind):
            name = _select_tool(declared, "shell")
            if not name:
                raise ValueError(f"no {kind} or shell tool")
            args = _schema_args(declared[name], {"command": _shell_command(kind, values)})
        else:
            name, args = _tool_call_for(body, path, kind, values)
        if name not in declared:
            raise ValueError(f"undeclared tool {name}")
        calls.append((name, args, malformed))
    return calls


def encode(harness, body, calls, text):
    """Return content type and bytes in the provider's native streaming format."""
    model = body.get("model", "gpt-4o")
    def sse(events, done=False):
        data = "".join("data: " + json.dumps(e) + "\n\n" for e in events)
        return (data + ("data: [DONE]\n\n" if done else "")).encode()
    if harness == "codex":
        items = []
        for i, (name, args, bad) in enumerate(calls):
            items.append(dict(id=f"fc_{i}", call_id=f"call_{i}", type="function_call",
                              name=name, arguments="{invalid" if bad else json.dumps(args), status="completed"))
        if not items:
            items.append(dict(id="msg_0", type="message", role="assistant", status="completed",
                              content=[dict(type="output_text", text=text or "done", annotations=[])]))
        response = dict(id="resp_fixture", object="response", model=model, created_at=1,
                        status="completed", output=items)
        events = [dict(type="response.created", response=dict(response, output=[], status="in_progress"))]
        for i, item in enumerate(items):
            events.append(dict(type="response.output_item.added", output_index=i, item=item))
            if item["type"] == "function_call":
                events.append(dict(type="response.function_call_arguments.delta", item_id=item["id"],
                                   output_index=i, delta=item["arguments"]))
                events.append(dict(type="response.function_call_arguments.done", item_id=item["id"],
                                   output_index=i, arguments=item["arguments"]))
            events.append(dict(type="response.output_item.done", output_index=i, item=item))
        events.append(dict(type="response.completed", response=response))
        return "text/event-stream", sse(events)
    if harness == "claude":
        blocks = [dict(type="tool_use", id=f"toolu_{i}", name=name, input=args)
                  for i, (name, args, _) in enumerate(calls)] or [dict(type="text", text=text or "done")]
        msg = dict(id="msg_fixture", type="message", role="assistant", model=model, content=blocks,
                   stop_reason="tool_use" if calls else "end_turn", stop_sequence=None,
                   usage=dict(input_tokens=100, output_tokens=40))
        if not body.get("stream"):
            return "application/json", json.dumps(msg).encode()
        events = [dict(type="message_start", message=dict(msg, content=[], stop_reason=None))]
        for i, block in enumerate(blocks):
            if block["type"] == "tool_use":
                events.extend([dict(type="content_block_start", index=i, content_block=dict(block, input={})),
                               dict(type="content_block_delta", index=i, delta=dict(type="input_json_delta",
                                    partial_json="{invalid" if calls[i][2] else json.dumps(block["input"])))])
            else:
                events.extend([dict(type="content_block_start", index=i, content_block=dict(type="text", text="")),
                               dict(type="content_block_delta", index=i, delta=dict(type="text_delta", text=block["text"]))])
            events.append(dict(type="content_block_stop", index=i))
        events.extend([dict(type="message_delta", delta=dict(stop_reason=msg["stop_reason"], stop_sequence=None),
                            usage=dict(output_tokens=40)), dict(type="message_stop")])
        return "text/event-stream", "".join(
            "event: " + e["type"] + "\ndata: " + json.dumps(e) + "\n\n" for e in events
        ).encode()
    if harness == "gemini":
        parts = [dict(functionCall=dict(name=name, args={"file_path": 7} if bad else args))
                 for name, args, bad in calls]
        candidate = dict(candidates=[dict(index=0, content=dict(role="model", parts=parts or [dict(text=text or "done")]),
                                         finishReason="STOP")])
        if ":streamGenerateContent" in body.get("_path", ""):
            return "text/event-stream", sse([candidate])
        return "application/json", json.dumps(candidate).encode()
    tc = [dict(index=i, id=f"call_{i}", type="function",
               function=dict(name=name, arguments="{invalid" if bad else json.dumps(args)))
          for i, (name, args, bad) in enumerate(calls)]
    if body.get("stream"):
        base = dict(id="fixture", object="chat.completion.chunk", created=1, model=model)
        delta = dict(role="assistant", tool_calls=tc) if tc else dict(role="assistant", content=text or "done")
        return "text/event-stream", sse([dict(base, choices=[dict(index=0, delta=delta, finish_reason=None)]),
                                        dict(base, choices=[dict(index=0, delta={}, finish_reason="tool_calls" if tc else "stop")])], True)
    message = dict(role="assistant", content=text)
    if tc:
        message["tool_calls"] = tc
    return "application/json", json.dumps(dict(id="fixture", object="chat.completion", model=model,
        choices=[dict(index=0, message=message, finish_reason="tool_calls" if tc else "stop")],
        usage=dict(prompt_tokens=100, completion_tokens=40, total_tokens=140))).encode()
