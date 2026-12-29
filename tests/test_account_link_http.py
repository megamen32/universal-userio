"""Exercise the real product API and browser handler against a fake login."""
import json
import os
import secrets
import subprocess
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import pytest
from universal_userio.http_api import handler
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


@pytest.fixture
def web(tmp_path,monkeypatch,request):
    store=SQLiteUserIOStore(tmp_path/'test.sqlite')
    owner,_=store.create_user('fixture',secrets.token_hex(16))
    store.register_account(user_id=owner.user_id,account_id='telegram:1',provider='telegram',
                           display_name='Fixture',can_read=True,can_reply=True,credential_ref='fixture')
    scope = getattr(request, 'param', 'messenger_actions')
    permissions = (dict(grants=[dict(account_ref='telegram:1', access='read_only', chats=None)])
                   if scope == 'scoped_messenger' else dict(account_refs=['telegram:1']))
    key = PersonalTokens(store).create(owner.user_id, 'Test', scope=scope, **permissions)
    destination='https://example.invalid/return'
    monkeypatch.setenv('USERIO_LINK_SECRET',secrets.token_hex(32))
    monkeypatch.setenv('USERIO_LINK_KEYS',json.dumps({key['id']:{'name':'Example','returns':[destination]}}))
    server=ThreadingHTTPServer(('127.0.0.1',0),handler(UserIOService(store,object(),object()),token=secrets.token_hex(32)))
    base='http://127.0.0.1:'+str(server.server_port)
    thread=threading.Thread(target=server.serve_forever)
    thread.start()
    image = request.getfixturevalue('synthetic_qr') if 'synthetic_qr' in request.fixturenames else ''
    child=subprocess.Popen(['node',str(Path(__file__).with_name('account-link-fixture.mjs'))],
                           env={'FIXTURE_CORE':base,'FIXTURE_IMAGE':image,'PATH':os.environ['PATH'],'USERIO_LINK_SECRET':os.environ['USERIO_LINK_SECRET']},
                           stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
    try:
        origin=child.stdout.readline().strip()
        monkeypatch.setenv('USERIO_LINK_ORIGIN',origin.replace('http:', 'https:'))
        monkeypatch.setenv('USERIO_TELEGRAM_QR_URL',origin)
        def product(op,body):
            request=Request(base+'/v1/account-links/'+op,json.dumps(body).encode(),
                            {'Authorization':'Bearer '+key['token'],'Content-Type':'application/json'})
            with urlopen(request,timeout=5) as response:
                raw=response.read()
                assert not any(marker in raw for marker in (b'fixture-correct',b'fixture-wrong',b'tg://',b'data:image',b'password',b'cookie'))
                return json.loads(raw)
        first=product('start',dict(product_id='opaque',idempotency_key='attempt',return_url=destination))
        yield origin, first, product, destination, store, store.authenticate_token(key['token'])
    finally:
        child.terminate()
        logs=''.join(child.communicate(timeout=5))
        server.shutdown()
        server.server_close()
        thread.join()
        assert not any(marker in logs for marker in ('fixture-correct','fixture-wrong','tg://','data:image'))


def login(web):
    origin, first, product, destination, _, _ = web
    rid={'request_id':first['request_id']}
    def counts():
        return json.load(urlopen(origin+'/counts',timeout=3))
    def post(op,body,cookie=''):
        req=Request(origin+'/telegram-qr/link/'+op,json.dumps(body).encode(),
                    {'Origin':origin,'Content-Type':'application/json','Cookie':cookie})
        with urlopen(req,timeout=5) as response:
            return json.load(response),response.headers.get('Set-Cookie','').split(';')[0]
    ticket={'ticket':first['link'].split('#')[1]}
    view,cookie=post('claim',ticket)
    assert not view['consent'] and counts()['scans']==0
    with pytest.raises(HTTPError): post('claim',ticket)
    with pytest.raises(HTTPError): post('consent',rid)
    assert counts()['scans']==0
    post('consent',rid,cookie)
    def until(check):
        deadline=time.monotonic()+4
        while time.monotonic()<deadline:
            view=post('status',rid,cookie)[0]
            if check(view): return view
            time.sleep(.02)
        pytest.fail('browser state transition timed out')
    until(lambda v:v.get('image'))
    until(lambda v:v['password_needed'])
    post('password',dict(**rid,password='fixture-wrong'),cookie)
    until(lambda v:v.get('retry') and v['password_needed'])
    post('password',dict(**rid,password='fixture-correct'),cookie)
    done=until(lambda v:v['state']=='connected')
    assert done['return_url']==destination+'?request_id='+rid['request_id']
    assert product('read',rid)['account_ref']=='telegram:2'
    return post, cookie, counts


@pytest.mark.parametrize('person',[True,False])
def test_browser_consent_scan_retry_return_and_revoke(web,person):
    _, first, product, _, _, _ = web
    rid = {'request_id': first['request_id']}
    post, cookie, counts = login(web)
    if person: post('revoke',rid,cookie)
    else: product('revoke',rid)
    assert product('read',rid)['reason']=='revoked'
    assert counts()==dict(scans=1,exits=1,reads=2)
