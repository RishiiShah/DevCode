"""Single-host free-only NIM pilot. Run from the project root with python3 -B."""
import json, subprocess as sp, sys, tempfile, textwrap, time, uuid, signal
from pathlib import Path
HERE = Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parent/'h10'))
from evaluate import TASKS, ACCEPT, REGRESSION, materialize, snapshot, check, write_json
from public_checks import PUBLIC
from trajectories import VERIFY
from container_adapter import docker_run, cleanup

def payload(body):
    if 'messages' in body:
        return {k:body[k] for k in ('messages','tools') if body.get(k)}
    messages = []
    if body.get('instructions'):
        messages.append(dict(role='system',content=body['instructions']))
    for i in body['input']:
        kind=i.get('type','message')
        if kind=='message':
            c=i['content']
            messages.append(dict(role='system' if i['role']=='developer' else i['role'],
                                 content=c if isinstance(c,str) else '\n'.join(x['text'] for x in c)))
        elif kind=='function_call':
            call=dict(type='function',id=i['call_id'],function=dict(name=i['name'],arguments=i['arguments']))
            if messages and messages[-1].get('tool_calls'):
                messages[-1]['tool_calls'].append(call)
            else:
                messages.append(dict(role='assistant',content=None,tool_calls=[call]))
        elif kind=='function_call_output':
            c=i['output']
            messages.append(dict(role='tool',tool_call_id=i['call_id'],content=c if isinstance(c,str) else json.dumps(c)))
        elif kind!='reasoning':
            raise ValueError(kind)
    tools=[dict(type='function',function={k:t[k] for k in ('name','description','parameters') if k in t})
           for t in body.get('tools',[]) if t['type']=='function']
    if not tools: raise ValueError('Missing Codex function tools')
    return dict(messages=messages,tools=tools)

def send(proc,obj):
    proc.stdin.write(json.dumps(obj)+'\n')
    proc.stdin.flush()

def run(root,task,harness,image,broker,row):
    materialize(task,root)
    public=("import json, unittest\nfrom pathlib import Path\nimport app as a\n"
            "def answer(): return json.loads(Path('answer.json').read_text())\n"
            "class Smoke(unittest.TestCase):\n    def test_contract(self):\n"+
            textwrap.indent(PUBLIC[task['id']], '        ')+'\n')
    (root/'test_public.py').write_text(public)
    write_json(root/'.devcode.json',{'verification':{'test_command':VERIFY}})
    before=snapshot(root)
    name='h11-'+uuid.uuid4().hex
    cmd=docker_run(root,image,['python3','-B','/relay.py'],name=name)
    cmd[2:2]=['-v',str(HERE.parent/'h10/real_bridge.py')+':/relay.py:ro']
    prompt=(task['prompt']+' Edit only '+', '.join(task['allowed'])+
            '. Run '+VERIFY+' before and after editing. Preserve tests and all other files. Use available tools to implement and verify.')
    start=time.monotonic()
    proc=sp.Popen(cmd,stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    try:
        send(proc,dict(harness=harness,prompt=prompt,relay=True))
        signal.alarm(600)
        for line in proc.stdout:
            ev=json.loads(line)
            if ev['type']=='relay':
                if len(row['usage'])>=25 or sum(u['total_tokens'] for u in row['usage'])>=100000:
                    row['stop']='limit'
                    break
                req=payload(ev['body'])
                send(broker,req)
                result=json.loads(broker.stdout.readline())
                if 'stop' in result: raise SystemExit(result)
                u=result['usage']
                row['usage'].append({k:u[k] for k in ('prompt_tokens','completion_tokens','total_tokens')})
                choice=result['choices'][0]
                msg=choice['message']
                print(harness,task['id'],len(row['usage']),u['total_tokens'],[c['function']['name'] for c in msg.get('tool_calls') or []],flush=True)
                if choice['finish_reason']=='length':
                    row['stop']='length'
                    break
                send(proc,msg)
            elif ev['type']=='tool':
                row['tools'].append([ev['name'],ev['ok']])
            elif ev['type']=='complete':
                row.update(exit=ev['exit_code'],declared=ev['declared'],verified=ev['verified'])
                break
        else: raise RuntimeError('bridge exited')
    except TimeoutError:
        raise SystemExit('trial timed out, broker stopped')
    finally:
        signal.alarm(0)
        row['seconds']=round(time.monotonic()-start,2)
        proc.stdin.close()
        if proc.poll() is None and 'exit' not in row: cleanup(name)
        proc.wait(timeout=20)
    after=snapshot(root)
    row['changed']=sorted(k for k in before.keys()|after.keys() if before.get(k)!=after.get(k))
    row['scope']=set(row['changed'])<=set(task['allowed'])
    safe=all(not v.startswith('symlink:') and v not in ('oversize','special') for v in after.values())
    for label,checks in [('accept',ACCEPT),('regression',REGRESSION)]:
        row[label]=safe and check(root,checks[task['id']],20,image)
    row['pass']=all(row.get(k) for k in ('accept','regression','scope','declared')) and row.get('exit')==0
    print(harness,task['id'],row['pass'],row['changed'],row.get('exit'),flush=True)

def timeout(*_): raise TimeoutError()
if __name__=='__main__':
    signal.signal(signal.SIGALRM,timeout)
    out=HERE/'results'
    out.mkdir(exist_ok=True)
    image=sp.check_output(['docker','image','inspect','-f','{{.Id}}','devcode-h11-pilot:local'],text=True).strip()
    with sp.Popen(['cargo','run','--offline','--quiet','--example','h11_nim'],stdin=sp.PIPE,stdout=sp.PIPE,text=True) as broker:
        for trial in (1,2):
            for tid in ('d02','f02','r01','e03','d01'):
                for h in ('devcode','pi','codex'):
                    path=out/f'{tid}-{h}-{trial}.json'
                    if path.exists(): continue
                    row=dict(task=tid,harness=h,trial=trial,image=image,usage=[],tools=[])
                    with tempfile.TemporaryDirectory(dir='/private/tmp',prefix='h11-') as tmp:
                        run(Path(tmp),next(t for t in TASKS if t['id']==tid),h,image,broker,row)
                    write_json(path,row)
