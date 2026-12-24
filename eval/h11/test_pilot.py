import unittest
from pilot import payload


class BridgeTest(unittest.TestCase):
    def test_codex_tool_history(self):
        req = payload(dict(instructions="guide", tools=[dict(type="function",name="read",parameters={})],
                           input=[dict(type="message",role="user",content=[dict(text="inspect")]),
                                  dict(type="function_call",name="read",arguments="{}",call_id="a"),
                                  dict(type="function_call_output",call_id="a",output="value")]))
        self.assertEqual([m['role'] for m in req['messages']], ['system','user','assistant','tool'])
        self.assertEqual(req['messages'][2]['tool_calls'][0]['id'],req['messages'][3]['tool_call_id'])
        self.assertEqual(req['tools'][0]['function']['name'],'read')

    def test_only_messages_and_tools_forwarded(self):
        self.assertEqual(payload(dict(messages=[{}], model='other',stream=True,base_url='other')),
                         {'messages':[{}]})
