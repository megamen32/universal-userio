"""Test-only loopback adapter harness for connector contract v1.

A new adapter supplies synthetic discovery/execute callbacks with the same
wire DTOs. The harness never connects to a real provider, creates an account,
or starts a production listener. It deliberately uses the existing
HttpConnector/ConnectorRegistry, not a competing gateway implementation.
"""
from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from universal_userio.connector_contract import HttpConnector


class LoopbackConnector:
    """One disposable fake endpoint with exact sent-request evidence.

    The callback adapter implements discover() and execute(request); returning
    None from execute models a lost HTTP response. Its effects model is
    explicitly synthetic. Scope/error tests can reuse this fixture for new
    adapters by substituting callbacks around the adapter under test.
    """
    def __init__(self, adapter):
        self.adapter=adapter
        self.requests=[]
        self.discoveries=0
        self.auth_failures=0
        self.invalid_http=0
        self.token='qa-fixture-token-'+adapter.account_ref
        fixture=self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self,*args):
                pass

            def allowed(self):
                if self.headers.get('Authorization')=='Bearer '+fixture.token:
                    return True
                fixture.auth_failures+=1
                self.reply(403,{'error':'forbidden'})
                return False

            def reply(self,status,body):
                data=json.dumps(body).encode()
                self.send_response(status)
                self.send_header('Content-Type','application/json')
                self.send_header('Content-Length',str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                if not self.allowed():
                    return
                if self.path!='/v1/capabilities':
                    fixture.invalid_http+=1
                    self.reply(404,{'error':'not_found'})
                    return
                fixture.discoveries+=1
                self.reply(200,fixture.adapter.discover())

            def do_POST(self):
                if not self.allowed():
                    return
                if self.path!='/v1/execute' or self.headers.get('Content-Type')!='application/json':
                    fixture.invalid_http+=1
                    self.reply(404,{'error':'invalid_request'})
                    return
                try:
                    length=int(self.headers['Content-Length'])
                    if not 0<length<=64*1024:
                        raise ValueError('invalid fixture body length')
                    request=json.loads(self.rfile.read(length))
                except (KeyError,TypeError,ValueError):
                    fixture.invalid_http+=1
                    self.reply(400,{'error':'invalid_request'})
                    return
                fixture.requests.append(request)
                response=fixture.adapter.execute(request)
                if response is None:
                    self.close_connection=True
                    return
                self.reply(200,response)

        # Localhost only, no caller-provided network destination.
        self.server=ThreadingHTTPServer(('127.0.0.1',0),Handler)
        self.thread=threading.Thread(target=self.server.serve_forever,
            kwargs={'poll_interval':0.05},daemon=True)
        self.connector=HttpConnector(f'http://127.0.0.1:{self.server.server_port}',
                                     token=self.token,timeout=1)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self,*args):
        self.server.shutdown()
        self.thread.join(timeout=2)
        self.server.server_close()
        assert not self.thread.is_alive()

    @property
    def mutations(self):
        return [row for row in self.requests if row.get('operation')=='reply']

    @property
    def effect_count(self):
        return self.adapter.effect_count

    def assert_wire(self):
        assert not self.auth_failures and not self.invalid_http
        assert self.discoveries
        for request in self.requests:
            assert set(request)=={'version','request_id','operation','account_ref','input'}
            assert type(request['version']) is int and request['version']==1
            assert isinstance(request['request_id'],str) and request['request_id']
            assert request['account_ref']==self.adapter.account_ref
            assert self.token not in json.dumps(request)


class SyntheticAdapter:
    """Tiny, complete fixture ledger for draft reply/reconcile only.

    This is not a provider emulator or a new contract. It has no transport
    other than the enclosing local HTTP test endpoint.
    """
    def __init__(self,account_ref,peer_ref,capabilities):
        self.account_ref=account_ref
        self.peer_ref=peer_ref
        self.capabilities=tuple(capabilities)
        self.conversation_id=None
        self.fault=None
        self.receipts={}
        self.effect_count=0

    def discover(self):
        return {'version':2 if self.fault=='discovery_version' else 1,
                'capabilities':list(self.capabilities)}

    @staticmethod
    def error(request,code,effect='none'):
        return {'version':1,'request_id':request.get('request_id'),'ok':False,
                'error':{'code':code,'effect':effect}}

    @staticmethod
    def success(request,result,*,effect=False):
        response={'version':1,'request_id':request['request_id'],'ok':True,'result':result}
        if effect:
            response['effect']='accepted'
        return response

    def execute(self,request):
        if (not isinstance(request,dict) or type(request.get('version')) is not int
                or request['version']!=1 or not isinstance(request.get('request_id'),str)
                or not request['request_id'] or not isinstance(request.get('input'),dict)):
            return self.error(request if isinstance(request,dict) else {},'invalid_request')
        if request.get('account_ref')!=self.account_ref:
            return self.error(request,'forbidden')
        operation,target=request.get('operation'),request['input']
        if operation not in self.capabilities:
            return self.error(request,'unsupported_operation')
        if self.fault=='execute_version':
            return {**self.success(request,{}),'version':2}
        if self.fault=='wrong_request':
            return {**self.success(request,{}),'request_id':'wrong-request'}
        if self.fault=='bad_ok':
            return {**self.success(request,{}),'ok':'true'}
        if self.fault=='unknown_error_code':
            return self.error(request,'invented_code')
        if self.fault=='forbidden_none':
            return self.error(request,'forbidden')
        if operation=='channels.read':
            if target!={'chat_id':self.conversation_id}:
                return self.error(request,'not_found')
            return self.success(request,{'chat':{'id':self.conversation_id,'messages':[]}})
        if target.get('peer_ref')!=self.peer_ref:
            return self.error(request,'forbidden')
        if operation=='reply':
            if (target.get('kind')!='draft' or target.get('conversation_id')!=self.conversation_id
                    or not isinstance(target.get('text'),str)):
                return self.error(request,'invalid_request')
            draft,generation,number=request['request_id'].rpartition(':')
            if not draft or generation!=':' or not number.isdigit():
                return self.error(request,'invalid_request')
            old=self.receipts.get(draft)
            if old:
                previous,receipt=old
                if previous!=target:
                    return self.error(request,'invalid_request')
            else:
                self.effect_count+=1
                receipt={'status':'sent','peer_ref':self.peer_ref,
                         'message_ref':'qa-native-'+str(self.effect_count)}
                self.receipts[draft]=(dict(target),receipt)
            if self.fault=='lost_ack':
                return None
            return self.success(request,receipt)
        if operation=='reconcile':
            # Complete synthetic ledger: absence here is proof of no fixture
            # effect, not a claim about native provider history.
            key=target.get('request_id')
            if not isinstance(key,str) or not key:
                return self.error(request,'invalid_request')
            row=self.receipts.get(key)
            return self.success(request,row[1] if row else {'status':'absent'},effect=True)
        return self.error(request,'unsupported_operation')
