"""Synthetic runtime binding receipts; all provider/ingress effects mocked."""
import sys
import types
import unittest
from unittest.mock import Mock, patch

from universal_userio import account_connections, matrix_ingress, rust_core_binding
from universal_userio.yandex import sync


class Store:
    def __init__(self, selected):
        self._core_read_evaluator=selected
    def user_preference(self, *args, **kwargs):
        return None


class RuntimeProjectionSelection(unittest.TestCase):
    def test_registered_matrix_reuses_selected_store_evaluator_and_rollback(self):
        for selected in (Mock(name='fixture-rust'),None):
            with self.subTest(native=selected is not None):
                service=types.SimpleNamespace(_store=Store(selected),receive=Mock())
                worker=account_connections.UserAccountPoller(service,vault=Mock())
                account={'user_id':'fixture-user','account_id':'fixture-account',
                         'homeserver':'https://fixture.invalid','access_token':'fixture',
                         'matrix_user_id':'@fixture:invalid'}
                reader=Mock()
                reader.poll.return_value=([],None)
                crypto=types.ModuleType('universal_userio.matrix_crypto')
                crypto.enabled_for=Mock(return_value=False)
                crypto.for_account=Mock(side_effect=AssertionError('unexpected crypto/provider boundary'))
                with patch.object(account_connections,'MatrixReader',return_value=reader) as make, \
                     patch.dict(sys.modules,{'universal_userio.matrix_crypto':crypto}):
                    worker.poll_matrix(account)
                kwargs={'include_own':True,'account_ref':account['account_id']}
                if selected is not None:
                    kwargs['projection_evaluator']=selected
                make.assert_called_once_with(account['homeserver'],account['access_token'],('*',),
                                             account['matrix_user_id'],**kwargs)
                reader.poll.assert_called_once_with('',limit=1000)
                crypto.for_account.assert_not_called()
                service.receive.assert_not_called()
                if selected is not None:
                    selected.assert_not_called()

    def test_registered_yandex_reuses_selected_store_evaluator_and_rollback(self):
        for selected in (Mock(name='fixture-rust'),None):
            with self.subTest(native=selected is not None):
                service=types.SimpleNamespace(_store=Store(selected))
                vault=Mock()
                secret={'account_id':'fixture-account'}
                vault.load.return_value=secret
                worker=account_connections.UserAccountPoller(service,vault=vault)
                account={'id':'fixture-account','user_id':'fixture-user',
                         'provider':'yandex','credential_ref':'fixture-only'}
                with patch.object(sync,'poll') as poll, \
                     patch.object(rust_core_binding,'configured_read_evaluator',
                                  side_effect=AssertionError('must reuse already selected evaluator')):
                    worker.poll_registered(account)
                kwargs={}
                if selected is not None:
                    kwargs['projection_evaluator']=selected
                poll.assert_called_once_with(service,secret,**kwargs)
                vault.load.assert_called_once_with('fixture-only',user_id='fixture-user',provider='yandex')

    def test_standalone_matrix_selects_once_before_mock_ingress_registration(self):
        for selected in (Mock(name='fixture-rust'),None):
            with self.subTest(native=selected is not None):
                events=[]
                def select():
                    events.append('select')
                    return selected
                sink=Mock()
                sink.register_account.side_effect=lambda **k: events.append('register')
                stop=Mock()
                stop.is_set.return_value=True  # no polling or provider startup
                env={'USERIO_API_TOKEN':'fixture','USERIO_MATRIX_USER_ID':'@fixture:invalid',
                     'USERIO_MATRIX_HOMESERVER':'https://fixture.invalid',
                     'USERIO_MATRIX_ACCESS_TOKEN':'fixture','USERIO_MATRIX_ROOM_IDS':'!r:invalid'}
                with patch.object(matrix_ingress.os,'environ',env), \
                     patch.object(matrix_ingress,'UserIOIngressClient',return_value=sink), \
                     patch.object(matrix_ingress,'MatrixReader') as make, \
                     patch.object(matrix_ingress.threading,'Event',return_value=stop), \
                     patch.object(matrix_ingress.signal,'signal'), \
                     patch.object(rust_core_binding,'configured_read_evaluator',side_effect=select) as chooser:
                    self.assertEqual(matrix_ingress.main(),0)
                chooser.assert_called_once_with()
                kwargs={'account_ref':'matrix'}
                if selected is not None:
                    kwargs['projection_evaluator']=selected
                make.assert_called_once_with('https://fixture.invalid','fixture',('!r:invalid',),
                                             '@fixture:invalid',**kwargs)
                self.assertEqual(events,['select','register'])
                make.return_value.poll.assert_not_called()


    def test_explicit_python_rollback_does_not_import_native_extension(self):
        stop=Mock()
        stop.is_set.return_value=True
        env={'USERIO_CORE_READ_VALIDATION':'python','USERIO_API_TOKEN':'fixture',
             'USERIO_MATRIX_USER_ID':'@fixture:invalid','USERIO_MATRIX_HOMESERVER':'https://fixture.invalid',
             'USERIO_MATRIX_ACCESS_TOKEN':'fixture','USERIO_MATRIX_ROOM_IDS':'!r:invalid'}
        with patch.object(matrix_ingress.os,'environ',env), \
             patch.object(matrix_ingress,'UserIOIngressClient'), \
             patch.object(matrix_ingress,'MatrixReader') as make, \
             patch.object(matrix_ingress.threading,'Event',return_value=stop), \
             patch.object(matrix_ingress.signal,'signal'), \
             patch.object(rust_core_binding.importlib,'import_module',side_effect=AssertionError('unexpected import')) as importer:
            self.assertEqual(matrix_ingress.main(),0)
        importer.assert_not_called()
        make.assert_called_once_with('https://fixture.invalid','fixture',('!r:invalid',),'@fixture:invalid',account_ref='matrix')

    def test_missing_rust_evaluator_refuses_before_mock_ingress_effects(self):
        with patch.object(matrix_ingress.os,'environ',{'USERIO_CORE_READ_VALIDATION':'rust'}), \
             patch.object(matrix_ingress,'UserIOIngressClient') as sink, \
             patch.object(matrix_ingress,'MatrixReader') as make, \
             patch.object(rust_core_binding.importlib,'import_module',side_effect=ImportError('fixture')):
            with self.assertRaisesRegex(RuntimeError,'rust_core_binding_unavailable'):
                matrix_ingress.main()
        sink.assert_not_called()
        make.assert_not_called()


if __name__=='__main__':
    unittest.main()
