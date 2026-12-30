"""Focused integration: captioned MAX files, exact indexed bytes and upload.

Expected 5s; emergency 50s. Detects missing metadata and Cyrillic-header crash.
No real provider writes: all native operations use the fixture client.
"""
import base64
import hashlib
import json
import threading
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.parse import unquote
from urllib.request import Request, urlopen

import pytest

from test_max_web_delivery import setup
from universal_userio.http_api import handler
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector


@pytest.fixture
def web(tmp_path):
    store, transport, service, cid = setup(tmp_path)
    attachments=[{'kind':'file','filename':'Арматура.pdf','size':12},
                 {'kind':'file','filename':'картинка.png','size':8}]
    for idx, attachment in enumerate(attachments):
        store.upsert_attachment(source='max',message_id='max-0-123',
            attachment={**attachment,'idx':idx},user_id=store.default_user_id)
    native=[{'_type':'FILE','name':'Арматура.pdf','fileId':7},
            {'_type':'FILE','name':'картинка.png','fileId':8}]
    reads=[]
    service.max_client.get_message=lambda **kw: {'id':123,'attaches':native}
    service.max_client.media_reference=lambda **kw: (reads.append(kw) or {'url':'https://file.mycdn.me/'+str(kw['attachment']['fileId'])})
    session=store.create_oauth_session(store.default_user_id)
    server=ThreadingHTTPServer(('127.0.0.1',0),handler(service,token='fixture'))
    thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start()
    def request(path='', *, method='GET', payload=None, authenticated=True):
        req=Request(f'http://127.0.0.1:{server.server_port}'+path,method=method,
            data=json.dumps(payload).encode() if payload else None,
            headers={**({'Cookie':'userio_web_session='+session} if authenticated else {}),
                     'Content-Type':'application/json'})
        try:
            with urlopen(req) as response:return response.status,response.headers,response.read()
        except HTTPError as error:return error.code,error.headers,error.read()
    yield request, cid, reads, transport
    server.shutdown();server.server_close();thread.join();store._connection.close()


def test_captioned_max_metadata_exposes_filename_size_mime_without_downloading(web):
    request,cid,reads,_=web
    code,_,body=request(f'/v1/conversations/{cid}/media/max-0-123?attachment_index=1')
    meta=json.loads(body)
    assert code==200 and meta['available'] is True
    assert (meta['filename'],meta['size'],meta['content_type'])==('картинка.png',8,'image/png')
    assert meta['download_url'].endswith('/raw?attachment_index=1')
    assert len(meta['attachments'])==2 and meta['attachments'][0]['filename']=='Арматура.pdf'
    assert reads==[]


def test_max_raw_download_uses_exact_index_and_unicode_filename(web, monkeypatch):
    request,cid,reads,_=web
    monkeypatch.setattr('universal_userio.matrix_max_media.fetch_native_url',lambda url,**kw:(url.rsplit('/',1)[1].encode(),'application/pdf'))
    code,headers,body=request(f'/v1/conversations/{cid}/media/max-0-123/raw?attachment_index=1')
    assert code==200 and body==b'8'
    assert int(headers['Content-Length'])==len(body)
    assert headers['X-Content-SHA256']==hashlib.sha256(body).hexdigest()
    assert reads[0]['attachment']['fileId']==8
    assert "filename*=UTF-8''" in headers['Content-Disposition']
    assert unquote(headers['Content-Disposition'].split("filename*=UTF-8''")[1])=='картинка.png'


def test_registered_connector_serves_indexed_media_over_http(tmp_path):
    from http.server import BaseHTTPRequestHandler

    calls = []
    state = {'data': b'synthetic connector bytes', 'padding': 0, 'denied': False}
    class Connector(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def reply(self, value):
            body = json.dumps(value).encode()
            self.send_response(200)
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        def do_GET(self):
            self.reply({'version': 1, 'capabilities': ['download']})
        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            calls.append(request)
            if state['denied']:
                self.reply({'version': 1, 'request_id': request['request_id'], 'ok': False,
                            'error': {'code': 'forbidden', 'effect': 'none'}})
                return
            data = state['data']
            self.reply({'version': 1, 'request_id': request['request_id'], 'ok': True, 'effect': 'accepted',
                        'result': {'kind': 'file', 'status': 'ready', 'filename': 'картинка.png',
                                   'mimeType': 'image/png', 'bytes': len(data), 'sha256': hashlib.sha256(data).hexdigest(),
                                   'dataBase64': base64.b64encode(data).decode(), 'partial': False,
                                   'padding': 'x' * state['padding']}})

    store, _, service, cid = setup(tmp_path)
    service.max_client.get_message = lambda **_: pytest.fail('registered connector fell back to provider')
    for idx in range(100):
        store.upsert_attachment(source='max', message_id='max-0-123', user_id=store.default_user_id,
                                attachment={'idx': idx, 'kind': 'file', 'filename': 'картинка.png', 'size': 8})
    connector = ThreadingHTTPServer(('127.0.0.1', 0), Connector)
    thread = threading.Thread(target=connector.serve_forever, daemon=True)
    thread.start()
    service.connector_registry = ConnectorRegistry({(store.default_user_id, 'max'): [
        HttpConnector(f'http://127.0.0.1:{connector.server_port}', token='synthetic')]})
    session = store.create_oauth_session(store.default_user_id)
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='fixture'))
    web_thread = threading.Thread(target=server.serve_forever, daemon=True)
    web_thread.start()
    def get(path):
        request = Request(f'http://127.0.0.1:{server.server_port}' + path,
                          headers={'Cookie': 'userio_web_session=' + session})
        try:
            with urlopen(request) as response:
                return response.status, response.headers, response.read()
        except HTTPError as error:
            return error.code, error.headers, error.read()
    try:
        base = f'/v1/conversations/{cid}/media/max-0-123'
        status, _, body = get(base + '?attachment_index=1')
        assert status == 200 and json.loads(body)['available'] and not calls
        status, headers, body = get(base + '/raw?attachment_index=1')
        assert status == 200 and body == state['data']
        assert headers['Content-Type'] == 'image/png'
        assert int(headers['Content-Length']) == len(state['data'])
        assert headers['X-Content-SHA256'] == hashlib.sha256(state['data']).hexdigest()
        assert unquote(headers['Content-Disposition'].split("filename*=UTF-8''")[1]) == 'картинка.png'
        assert len(calls) == 1 and calls[0]['operation'] == 'download'
        assert calls[0]['account_ref'] == 'max' and calls[0]['input']['attachment_index'] == 1
        for index in (8, 99):
            assert get(base + f'/raw?attachment_index={index}')[0] == 200
            assert calls[-1]['input']['attachment_index'] == index
        before = len(calls)
        assert get(base + '/raw?attachment_index=100')[0] == 400
        assert get(f'/v1/conversations/foreign/media/max-0-123/raw')[0] == 404
        assert len(calls) == before
        state['data'] = b'x' * (2 * 1024 * 1024)
        assert get(base + '/raw')[2] == state['data']
        state['data'] += b'x'
        assert get(base + '/raw')[0] == 503
        state['data'] = b'x'
        state['padding'] = 3_000_000
        assert get(base + '/raw')[0] == 503
        state['padding'] = 0
        state['denied'] = True
        assert get(base + '/raw')[0] == 503
        state['denied'] = False
        state['padding'] = 2_000_000
        with pytest.raises(ValueError):
            HttpConnector(f'http://127.0.0.1:{connector.server_port}', token='synthetic').execute(
                {'operation': 'history', 'request_id': 'fixture'})
    finally:
        server.shutdown(); server.server_close(); web_thread.join()
        connector.shutdown(); connector.server_close(); thread.join(); store.close()


def check_other_registered_provider_http_metadata_and_raw(tmp_path, evaluator=None):
    from http.server import BaseHTTPRequestHandler
    from universal_userio.contracts import InboxMessage
    from universal_userio.store import SQLiteUserIOStore
    from universal_userio.service import UserIOService
    calls = []
    state = {'metadata': False}
    class Connector(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def reply(self, obj):
            raw = json.dumps(obj).encode(); self.send_response(200)
            self.send_header('Content-Length', str(len(raw))); self.end_headers(); self.wfile.write(raw)
        def do_GET(self): self.reply({'version': 1, 'capabilities': ['download'] + (['http.media.metadata'] if state['metadata'] else [])})
        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length']))); calls.append(request)
            if request['operation'] == 'http.media.metadata':
                self.reply({'version':1,'request_id':request['request_id'],'ok':True,'effect':'accepted',
                            'result':{'filename':'declared.txt','content_type':'text/plain','size':20}})
                return
            data = b'other synthetic file'
            self.reply({'version': 1, 'request_id': request['request_id'], 'ok': True, 'effect': 'accepted',
                'result': {'kind':'file','status':'ready','partial':False,'filename':'sample.txt',
                           'mimeType':'text/plain','bytes':len(data),'sha256':hashlib.sha256(data).hexdigest(),
                           'dataBase64':base64.b64encode(data).decode()}})
    store = SQLiteUserIOStore(tmp_path / 'other.sqlite'); user = store.default_user_id
    store.register_account(account_id='synthetic:one', provider='synthetic', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service = UserIOService(store, None, None)
    cid, _ = service.receive(InboxMessage('synthetic', 'item-1', 'fixture', 'fixture', 1, peer_id='peer',
        attachments=({'kind':'file','filename':'sample.txt','content_type':'text/plain','size':20,'idx':0},
                     {'kind':'file','idx':1,'filename':'stored.pdf','content_type':'application/pdf','size':12})),
        route_id='synthetic', account_ref='synthetic:one')
    message = store.conversation(cid, user_id=user)['messages'][0]['message_id']
    store._core_read_evaluator = evaluator
    connector = ThreadingHTTPServer(('127.0.0.1', 0), Connector)
    ct = threading.Thread(target=connector.serve_forever, daemon=True); ct.start()
    service.connector_registry = ConnectorRegistry({(user, 'synthetic:one'): [
        HttpConnector(f'http://127.0.0.1:{connector.server_port}', token='synthetic')]})
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='fixture'))
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    from urllib.parse import quote
    root = f'http://127.0.0.1:{server.server_port}/v1/conversations/{quote(cid,safe="")}/media/{quote(message,safe="")}'
    def get(url): return urlopen(Request(url, headers={'Authorization':'Bearer fixture'}), timeout=5)
    try:
        with get(root) as response:
            assert json.load(response)['available'] is True and not calls
        with get(root + '/raw') as response:
            assert response.read() == b'other synthetic file'
        assert len(calls) == 1 and calls[0]['account_ref'] == 'synthetic:one'
        state['metadata'] = True
        with get(root + '?attachment_index=1') as response:
            metadata = json.load(response)
        assert (metadata['filename'], metadata['content_type'], metadata['size']) == ('declared.txt', 'text/plain', 20)
        assert (metadata['attachments'][1]['filename'], metadata['attachments'][1]['content_type'],
                metadata['attachments'][1]['size']) == ('declared.txt', 'text/plain', 20)
        assert metadata['attachments'][0]['filename'] == 'sample.txt'
        assert metadata['download_url'].endswith('/raw?attachment_index=1')
        assert metadata['attachments'][1]['download_url'] == metadata['download_url']
        assert metadata['attachments'][0]['download_url'].endswith('/raw?attachment_index=0')
        assert calls[-1]['input']['attachment_index'] == 1
        assert len(calls) == 2 and calls[-1]['operation'] == 'http.media.metadata'
        service.connector_registry.local_media_factories['synthetic'] = lambda *_: pytest.fail('explicit binding fell through')
        existing = service.connector_registry.registrations[(user, 'synthetic:one')][0]
        service.connector_registry = ConnectorRegistry({(user, 'synthetic:one'): [existing, existing]})
        for suffix in ('', '/raw'):
            with pytest.raises(HTTPError): get(root + suffix)
        assert len(calls) == 2
    finally:
        server.shutdown(); server.server_close(); thread.join()
        connector.shutdown(); connector.server_close(); ct.join(); store.close()


def test_other_registered_provider_http_metadata_and_raw(tmp_path):
    check_other_registered_provider_http_metadata_and_raw(tmp_path)


def test_selected_metadata_projection_through_actual_registered_http_route(tmp_path):
    requests = []
    def evaluator(raw):
        request = json.loads(raw)
        assert request['operation'] == 'attachment.project_metadata'
        requests.append(request['input'])
        return json.dumps({'version':1,'request_id':request['request_id'],'ok':True,
                           'result':request['input']}).encode()
    check_other_registered_provider_http_metadata_and_raw(tmp_path,evaluator)
    assert requests == [{'filename':'declared.txt','content_type':'text/plain','size_decimal':'20'}]


@pytest.mark.parametrize('metadata, expected', [
    ({'filename':'файл.txt','content_type':'text/plain','size':0,'provider_url':'discard'},
     {'filename':'файл.txt','content_type':'text/plain','size':0}),
    ({'filename':'','content_type':'','size':2**100}, {'filename':'','content_type':'','size':2**100}),
    ({'filename':'file','content_type':'text/plain','size':True}, None),
    ({'filename':'file','content_type':'text/plain','size':-1}, None),
    ({'filename':['file'],'content_type':'text/plain','size':1}, None),
    ({'filename':'file','content_type':None,'size':1}, None),
])
def test_metadata_reference_display_contract(metadata,expected):
    from universal_userio.http_api import _project_attachment_metadata
    assert _project_attachment_metadata(metadata) == expected


@pytest.mark.parametrize('failure',['exception','wrong-id','invented-filename','invented-size','extra'])
def test_selected_metadata_rejects_invalid_returns_without_fallback(failure):
    from universal_userio.http_api import _project_attachment_metadata
    def evaluator(raw):
        request = json.loads(raw)
        if failure == 'exception': raise RuntimeError('synthetic failure')
        result = request['input']
        if failure == 'wrong-id': request['request_id'] = 'foreign'
        if failure == 'invented-filename': result['filename'] = 'foreign'
        if failure == 'invented-size': result['size_decimal'] = '2'
        if failure == 'extra': result['private'] = 'discard'
        return json.dumps({'version':1,'request_id':request['request_id'],'ok':True,'result':result}).encode()
    assert _project_attachment_metadata({'filename':'file','content_type':'text/plain','size':1},evaluator=evaluator) is None


def test_local_binding_capabilities_choose_http_handlers(tmp_path):
    from universal_userio.contracts import InboxMessage, ChannelFile
    from universal_userio.store import SQLiteUserIOStore
    from universal_userio.service import UserIOService
    store = SQLiteUserIOStore(tmp_path / 'local.sqlite'); user = store.default_user_id
    store.register_account(account_id='local:fixture', provider='unusual', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service = UserIOService(store, None, None)
    cid, _ = service.receive(InboxMessage('unusual', 'item', 'fixture', 'body', 1, peer_id='peer',
        attachments=({'kind':'file','filename':'saved.txt','content_type':'text/plain','size':4},)),
        route_id='unusual', account_ref='local:fixture')
    message = store.conversation(cid, user_id=user)['messages'][0]['message_id']
    calls = []
    class Local:
        def capabilities(self): return ['http.media.metadata', 'http.media.download']
        def metadata(self, conv, attachments, payload, index):
            calls.append('metadata'); payload.update(available=True, reason='', filename='local.txt'); return 200, payload
        def download(self, conv, message, index):
            calls.append('download'); return 200, ChannelFile('local.txt', 'text/plain', b'data')
    service.connector_registry.local_media_factories['unusual'] = lambda *_: Local()
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='fixture'))
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    from urllib.parse import quote
    root = f'http://127.0.0.1:{server.server_port}/v1/conversations/{quote(cid,safe="")}/media/{quote(message,safe="")}'
    def get(url): return urlopen(Request(url, headers={'Authorization':'Bearer fixture'}), timeout=5)
    try:
        with get(root) as response: assert json.load(response)['filename'] == 'local.txt'
        assert calls == ['metadata']
        with get(root + '/raw') as response: assert response.read() == b'data'
        assert calls == ['metadata', 'download']
    finally:
        server.shutdown(); server.server_close(); thread.join(); store.close()


@pytest.mark.parametrize('suffix',['','/raw'])
@pytest.mark.parametrize('index',['-1','100','wrong','0&attachment_index=1'])
def test_bad_index_is_refused_before_native_read(web,suffix,index):
    request,cid,reads,_=web
    assert request(f'/v1/conversations/{cid}/media/max-0-123{suffix}?attachment_index={index}')[0]==400
    assert reads==[]


@pytest.mark.parametrize('suffix',['','/raw'])
def test_out_of_range_and_foreign_conversation_do_not_return_media(web,suffix):
    request,cid,reads,_=web
    assert request(f'/v1/conversations/{cid}/media/max-0-123{suffix}?attachment_index=2')[0]==404
    assert request(f'/v1/conversations/foreign/media/max-0-123{suffix}')[0]==404
    assert request(f'/v1/conversations/{cid}/media/max-0-123{suffix}',authenticated=False)[0]==401
    assert reads==[]


@pytest.mark.parametrize('filename,mime,data',[('проверка.pdf','application/pdf',b'%PDF-fixture'),('картинка.png','image/png',b'png-fixture')])
def test_max_web_upload_stages_original_bytes_without_provider_send(web,filename,mime,data):
    request,cid,reads,transport=web
    payload={'filename':filename,'mime_type':mime,'data_base64':base64.b64encode(data).decode(),
             'sha256':hashlib.sha256(data).hexdigest(),'request_id':'web-upload-fixture-00001'}
    status_path=f'/v1/conversations/{cid}/uploads?request_id='+payload['request_id']
    absent=request(status_path)
    assert absent[0]==200 and json.loads(absent[2])=={'state':'absent'}
    first=request(f'/v1/conversations/{cid}/uploads',method='POST',payload=payload)
    recovered=request(status_path)
    assert recovered[0]==200
    receipt=json.loads(recovered[2])
    assert receipt['state']=='staged' and receipt['sha256']==payload['sha256']
    assert receipt['upload_id']==json.loads(first[2])['upload_id']
    assert request(status_path,authenticated=False)[0]==401

    replay=request(f'/v1/conversations/{cid}/uploads',method='POST',payload=payload)
    assert first[0]==replay[0]==201
    meta=json.loads(first[2]);assert meta['filename']==filename and meta['size']==len(data)
    assert meta['upload_id']==json.loads(replay[2])['upload_id']
    assert reads==[] and transport.sent==[]
