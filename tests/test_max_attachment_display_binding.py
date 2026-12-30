"""Actual MAX ingress callsite with fictional rows and injected pure evaluator."""
import ast
import os
from pathlib import Path
import threading
import unittest
from urllib.parse import urlsplit, parse_qs

SOURCE = Path(__file__).resolve().parents[1] / 'src/universal_userio/max_ingress.py'

class BindingError(ValueError):
    pass

def load(evaluate_result, error=BindingError):
    tree=ast.parse(SOURCE.read_text())
    functions=[n for n in tree.body if isinstance(n,ast.FunctionDef)
               and n.name in {'message_envelope','backfill','_attachment_display'}]
    ns={'urlsplit':urlsplit,'parse_qs':parse_qs,'evaluate_result':evaluate_result,
        'CoreBindingError':error,'threading':threading,'MaxIngressClient':object,'MaxClient':object}
    exec(compile(ast.Module(body=functions,type_ignores=[]),str(SOURCE),'exec'),ns)
    return ns

def example():
    return {'id':'fiction-message','time':1234,'sender':'fiction-sender','text':'fixture',
            'attaches':[None,{'_type':'PhOtO','fileId':'fiction-file','name':'old.txt',
                            'fileName':None,'mimeType':None,'size':0,'token':'never-cross'},
                        {'type':'','name':'fallback.txt','mimeType':'text/plain'},
                        {'type':'FILE','fileName':'','name':'older.txt'}]}

def pure_reference(_evaluator, operation, payload):
    if operation!='max.project_attachment_display':
        raise AssertionError(operation)
    present=payload['present']
    fields={}
    if 'fileName' in present: fields['filename']='fileName'
    elif 'name' in present: fields['filename']='name'
    if 'mimeType' in present: fields['content_type']='mimeType'
    if 'size' in present: fields['size']='size'
    return {'kind':payload['kind'] or 'unknown','fields':fields}

class MaxAttachmentDisplayBinding(unittest.TestCase):
    def test_selected_ingress_projection_matches_legacy_and_keeps_private_fields_local(self):
        seen=[]
        def evaluate(marker, operation, payload):
            self.assertIs(marker, selected)
            self.assertEqual(set(payload),{'kind','present'})
            self.assertTrue(set(payload['present']) <= {'name','fileName','mimeType','size'})
            seen.append(payload)
            return pure_reference(marker,operation,payload)
        selected=object()
        ns=load(evaluate)
        legacy=ns['message_envelope'](example(),chat_id='fiction-room',own_id='fiction-owner')
        native=ns['message_envelope'](example(),chat_id='fiction-room',own_id='fiction-owner',
                                      attachment_evaluator=selected)
        self.assertEqual(native,legacy)
        self.assertEqual(len(seen),3)
        self.assertEqual(native['attachments'][0]['filename'],None)
        self.assertEqual(native['attachments'][0]['size'],0)
        self.assertEqual(native['attachments'][0]['attachment_id'],'fiction-file')
        self.assertEqual(native['attachments'][1]['kind'],'unknown')
        self.assertEqual(native['attachments'][2]['filename'],'')
        self.assertNotIn('token',str(seen))

    def test_selected_malformed_result_never_falls_back(self):
        for fields in ({'filename':'token'},
                       {'filename':'name','content_type':'mimeType','size':'size'}):
            ns=load(lambda *a:{'kind':'photo','fields':fields})
            with self.assertRaises(BindingError):
                ns['message_envelope'](example(),chat_id='fiction-room',own_id='fiction-owner',
                                       attachment_evaluator=object())

    def test_real_backfill_passes_selected_evaluator_to_existing_projection(self):
        calls=[]
        def evaluate(marker,operation,payload):
            calls.append(marker)
            return pure_reference(marker,operation,payload)
        ns=load(evaluate);ns['_own_id']=lambda _:'fiction-owner'
        ns['chat_catalog']=lambda _:([{'id':'fiction-room','type':'DIALOG'}],{})
        ns['group_sender_names']=lambda *args:None
        class Client:
            def history(self,chat_id,backward):
                self.seen=(chat_id,backward)
                return [example()]
        class Sink:
            def __init__(self):self.messages=[]
            def send_max_message(self,**kwargs):self.messages.append(kwargs)
        selected=object();sink=Sink();client=Client()
        self.assertEqual(ns['backfill'](sink,client,attachment_evaluator=selected),1)
        self.assertEqual(calls,[selected]*3)
        self.assertEqual(client.seen,('fiction-room',30))
        self.assertEqual(len(sink.messages),1)
        legacy_sink=Sink();legacy_client=Client()
        self.assertEqual(ns['backfill'](legacy_sink,legacy_client),1)
        self.assertEqual(legacy_client.seen,client.seen)
        self.assertEqual(legacy_sink.messages,sink.messages)

    def test_existing_entrypoint_selects_once_and_threads_both_ingress_reads(self):
        tree=ast.parse(SOURCE.read_text())
        funcs={n.name:n for n in tree.body if isinstance(n,ast.FunctionDef)}
        def selected_calls(func,names):
            return [n for n in ast.walk(func) if isinstance(n,ast.Call)
                    and isinstance(n.func,ast.Name) and n.func.id in names]
        main=funcs['main']
        self.assertEqual(len(selected_calls(main,{'configured_read_evaluator'})),1)
        for func,names in ((main,{'backfill','run_loop'}),
                           (funcs['run_loop'],{'backfill','message_envelope'})):
            calls=selected_calls(func,names)
            self.assertEqual(len(calls),2)
            for call in calls:
                self.assertTrue(any(k.arg=='attachment_evaluator' and
                    isinstance(k.value,ast.Name) and k.value.id=='attachment_evaluator'
                    for k in call.keywords))

    @unittest.skipUnless(os.environ.get('USERIO_TEST_NATIVE_CORE')=='1','installed core CI only')
    def test_installed_native_matches_legacy(self):
        from _userio_core import evaluate
        from universal_userio.rust_core_binding import evaluate_result,CoreBindingError
        ns=load(evaluate_result,CoreBindingError)
        legacy=ns['message_envelope'](example(),chat_id='fiction-room',own_id='fiction-owner')
        native=ns['message_envelope'](example(),chat_id='fiction-room',own_id='fiction-owner',
                                      attachment_evaluator=evaluate)
        self.assertEqual(native,legacy)

if __name__=='__main__':unittest.main()
