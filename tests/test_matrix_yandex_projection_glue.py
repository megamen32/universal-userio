"""Mocked pure-evaluator entrypoint tests; no provider transport or real accounts."""
import json
import unittest

from universal_userio.channels.matrix import MatrixMessage, MatrixReader
from universal_userio.rust_core_binding import CoreBindingError
from universal_userio.yandex.sync import project


def evaluator(handler):
    def evaluate(raw):
        request=json.loads(raw)
        assert set(request)=={'version','request_id','operation','input'} and request['version']==1
        result=handler(request['operation'],request['input'])
        return json.dumps({'version':1,'request_id':request['request_id'],'ok':True,'result':result}).encode()
    return evaluate

def no_transport(*args, **kwargs):
    raise AssertionError('unexpected transport')

def event(event_id,sender='fixture-peer',body='synthetic'):
    return {'event_id':event_id,'sender':sender,'type':'m.room.message','origin_server_ts':1500,
            'content':{'msgtype':'m.text','body':body}}

def sync_data(rooms):
    return {'next_batch':'c2','rooms':{'join':{room:{'timeline':timeline} for room,timeline in rooms}}}

def yandex_chat():
    return {'ChatId':'fixture-peer','ChatInfo':{'Name':'Fixture'},
            'Messages':[{'ServerMessage':{'ServerMessageInfo':{'Timestamp':1000000,
              'From':{'Guid':'fixture-other','DisplayName':'Fixture sender'}},
              'ClientMessage':{'Plain':{'Text':{'MessageText':'fixture text'},'Image':{'FileInfo':{'fixture':1}}}}}}]}

ACCOUNT={'account_id':'fixture-account','guid':'fixture-self','user_id':'fixture-owner','untouched':'must not be serialized'}


class ProjectionGlue(unittest.TestCase):
    def test_matrix_poll_uses_native_consumed_before_next_gap(self):
        requests=[]; gaps=[]
        def handle(operation,value):
            assert operation=='matrix.project_room'
            requests.append(value)
            if value['room_id']=='r1':
                self.assertEqual(value['limit'],2)
                self.assertIsNone(value['events'][0]['event_id'])
                return {'messages':[],'consumed':1}
            self.assertEqual(value['limit'],1)
            self.assertEqual(value['events'][0]['event_id'],'e2')
            return {'messages':[{'room_id':'r2','event_id':'e2','sender':'fixture-peer',
                    'body':'synthetic','received_at':1.5,'direction':'incoming'}],'consumed':1}
        reader=MatrixReader('https://fixture.invalid','fixture',('r1','r2'),'fixture-self',
                            runner=no_transport,projection_evaluator=evaluator(handle))
        def gap(room,start,stop,limit,budget):
            gaps.append((room,start,stop,limit))
            return [event('e2')]
        reader._gap=gap
        data=sync_data([('r1',{'events':[event(None)]}),
                        ('r2',{'limited':True,'prev_batch':'p','events':[]})])
        messages,nxt=reader.poll('c1',limit=2,data=data)
        self.assertEqual(gaps,[('r2','p','c1',1)])
        self.assertEqual(nxt,'c2')
        self.assertEqual(messages,[MatrixMessage('r2','e2','fixture-peer','synthetic',1.5)])
        self.assertEqual(len(requests),2)

    def test_matrix_native_duplicates_log_once_without_event_data(self):
        def handle(operation, value):
            self.assertEqual(len(value['events']), 2)
            return {'messages':[{'room_id':'r','event_id':'e','sender':'fixture-peer',
                    'body':'synthetic','received_at':1.5,'direction':'incoming'}],
                    'consumed':1,'duplicate_events':1}
        reader=MatrixReader('https://fixture.invalid','fixture',('r',),'fixture-self',
                            runner=no_transport,projection_evaluator=evaluator(handle))
        with self.assertLogs('universal_userio.channels.matrix', level='INFO') as logs:
            messages, cursor = reader.poll('c1', data=sync_data([('r',{'events':[event('e'),event('e')]})]))
        self.assertEqual((len(messages), cursor), (1, 'c2'))
        self.assertEqual([row.getMessage() for row in logs.records],
                         ['Matrix projection skipped reason=duplicate_event_id count=1'])

    def test_matrix_injected_rejection_never_uses_python_fallback(self):
        calls=[]
        def handle(operation,value):
            calls.append(operation)
            return {'error':'batch_limit'}
        reader=MatrixReader('https://fixture.invalid','fixture',('r',),'fixture-self',
                            runner=no_transport,projection_evaluator=evaluator(handle))
        data=sync_data([('r',{'events':[event('e')]})])
        with self.assertRaisesRegex(RuntimeError,'Matrix batch exceeds limit'):
            reader.poll('c1',limit=0,data=data)
        self.assertEqual(calls,['matrix.project_room'])
        # With no selected evaluator the established Python path still runs.
        legacy=MatrixReader('https://fixture.invalid','fixture',('r',),'fixture-self',runner=no_transport)
        self.assertEqual(legacy.poll('c1',data=data)[0],[MatrixMessage('r','e','fixture-peer','synthetic',1.5)])
        self.assertEqual(reader.poll(None,data=data),([], 'c2'))
        self.assertEqual(len(calls),1)

    def test_matrix_deferred_malformed_duplicate_and_reject_wrong_projection(self):
        first=event('e')
        malformed=event('e');malformed['origin_server_ts']='invalid';malformed['content']='invalid'
        def handle(operation,value):
            self.assertEqual(value['events'][1]['kind'],'invalid_message')
            self.assertTrue(value['events'][1]['timestamp_invalid'])
            return {'messages':[{'room_id':'another','event_id':'e','sender':'fixture-peer',
                    'body':'synthetic','received_at':1.5,'direction':'incoming'}],'consumed':1}
        reader=MatrixReader('https://fixture.invalid','fixture',('r',),'fixture-self',
                            runner=no_transport,projection_evaluator=evaluator(handle))
        with self.assertRaises(CoreBindingError):
            reader.poll('c1',data=sync_data([('r',{'events':[first,malformed]})]))

    def test_matrix_injected_valid_messages_require_complete_ordered_projection(self):
        def row(event_id):
            return {'room_id':'r','event_id':event_id,'sender':'fixture-peer',
                    'body':'synthetic','received_at':1.5,'direction':'incoming'}
        data=sync_data([('r',{'events':[event('e1'),event('e2')]})])
        for messages,consumed in (([],2),([row('e1'),row('e1')],2),
                                  ([row('e2'),row('e1')],2),
                                  ([row('e1'),row('e2')],3)):
            with self.subTest(messages=messages,consumed=consumed):
                def handle(operation,value):
                    return {'messages':messages,'consumed':consumed}
                reader=MatrixReader('https://fixture.invalid','fixture',('r',),'fixture-self',
                                    runner=no_transport,projection_evaluator=evaluator(handle))
                with self.assertRaises(CoreBindingError):
                    reader.poll('c1',limit=3,data=data)

        # A missing sender/ID consumes the legacy batch budget but projects
        # nothing; duplicate and excluded own messages consume nothing.
        valid=sync_data([('r',{'events':[event('e1'),event('e1'),event('e2','fixture-self'),
                                         event(None),event('e3')]})])
        def good(operation,value):
            return {'messages':[row('e1'),row('e3')],'consumed':3}
        reader=MatrixReader('https://fixture.invalid','fixture',('r',),'fixture-self',
                            runner=no_transport,projection_evaluator=evaluator(good))
        self.assertEqual(reader.poll('c1',limit=3,data=valid),
                         MatrixReader('https://fixture.invalid','fixture',('r',),'fixture-self',
                                      runner=no_transport).poll('c1',limit=3,data=valid))

    def test_yandex_project_existing_rows_and_no_extra_account_fields(self):
        expected=list(project(yandex_chat(),ACCOUNT,reconciliation=False))[0]
        def handle(operation,value):
            self.assertEqual(operation,'yandex.project_chat')
            self.assertEqual(set(value),{'peer','partner_present','partner_display','chat_name','messages',
                                         'account_ref','own_guid','reconciliation'})
            self.assertEqual(value['account_ref'],ACCOUNT['account_id'])
            self.assertEqual(value['own_guid'],ACCOUNT['guid'])
            self.assertEqual(value['messages'][0]['text_kind'],'nested')
            self.assertEqual(value['messages'][0]['attachments']['image'],'{"fixture": 1}')
            keys=('source','message_id','sender','sender_name','body','attachments','received_at','edited_at',
                  'direction','peer_id','conversation_title','conversation_kind','sender_is_bot','reconciliation')
            return {'messages':[{key:getattr(expected,key) for key in keys}]}
        self.assertEqual(list(project(yandex_chat(),ACCOUNT,reconciliation=False,
                                      projection_evaluator=evaluator(handle))),[expected])

    def test_yandex_injected_valid_item_must_return_exactly_one_row(self):
        expected=list(project(yandex_chat(),ACCOUNT))[0]
        keys=('source','message_id','sender','sender_name','body','attachments','received_at','edited_at',
              'direction','peer_id','conversation_title','conversation_kind','sender_is_bot','reconciliation')
        row={key:getattr(expected,key) for key in keys}
        for payload in ([], [row,row]):
            with self.subTest(count=len(payload)):
                calls=[]
                def handle(operation,value):
                    calls.append(operation)
                    return {'messages':payload}
                with self.assertRaises(CoreBindingError):
                    list(project(yandex_chat(),ACCOUNT,projection_evaluator=evaluator(handle)))
                self.assertEqual(calls,['yandex.project_chat'])

    def test_yandex_injected_direct_batch_must_preserve_source_order(self):
        import copy
        from universal_userio.matrix_yandex_projection import yandex_project_chat
        chat=yandex_chat()
        second=copy.deepcopy(chat['Messages'][0])
        second['ServerMessage']['ServerMessageInfo']['Timestamp']=2000000
        chat['Messages'].append(second)
        expected=list(project(chat,ACCOUNT))
        keys=('source','message_id','sender','sender_name','body','attachments','received_at','edited_at',
              'direction','peer_id','conversation_title','conversation_kind','sender_is_bot','reconciliation')
        def handle(operation,value):
            self.assertEqual(operation,'yandex.project_chat')
            return {'messages':[{key:getattr(row,key) for key in keys} for row in reversed(expected)]}
        with self.assertRaises(CoreBindingError):
            yandex_project_chat(evaluator(handle),chat=chat,account_ref=ACCOUNT['account_id'],
                                own_guid=ACCOUNT['guid'],reconciliation=True)
        # Repeated input identities retain their source multiplicity; control
        # frames contribute no projected row.
        control=copy.deepcopy(second)
        control['ServerMessage']['ClientMessage']['Plain']={}
        chat['Messages'].extend([copy.deepcopy(second),control])
        expected=list(project(chat,ACCOUNT))
        def ordered(operation,value):
            self.assertEqual(operation,'yandex.project_chat')
            return {'messages':[{key:getattr(row,key) for key in keys} for row in expected]}
        got=yandex_project_chat(evaluator(ordered),chat=chat,account_ref=ACCOUNT['account_id'],
                                own_guid=ACCOUNT['guid'],reconciliation=True)
        self.assertEqual([row['message_id'] for row in got],[row.message_id for row in expected])
        self.assertEqual(len(got),3)

    def test_yandex_injected_wrong_peer_refused_without_fallback(self):
        expected=list(project(yandex_chat(),ACCOUNT))[0]
        calls=[]
        def handle(operation,value):
            calls.append(operation)
            keys=('source','message_id','sender','sender_name','body','attachments','received_at','edited_at',
                  'direction','peer_id','conversation_title','conversation_kind','sender_is_bot','reconciliation')
            return {'messages':[{**{key:getattr(expected,key) for key in keys},'peer_id':'another'}]}
        with self.assertRaises(CoreBindingError):
            list(project(yandex_chat(),ACCOUNT,projection_evaluator=evaluator(handle)))
        self.assertEqual(calls,['yandex.project_chat'])


if __name__=='__main__':
    unittest.main()
