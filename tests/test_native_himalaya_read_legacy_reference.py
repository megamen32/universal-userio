"""Synthetic legacy oracle for the native Himalaya JSON read port fixtures."""
import importlib.util
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "fixture_himalaya_reference", ROOT / "src/universal_userio/channels/gmail.py"
)
gmail = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = gmail
spec.loader.exec_module(gmail)

HTML = "<!DOCTYPE  HTML><p> First&nbsp;  word </p><div> second </div>"


class Runtime(unittest.TestCase):
    def test_existing_read_tool_shape_and_body_fixture(self):
        reader = gmail.HimalayaReader("not-a-real-binary", "fixture", snapshot_size=100,
                                       mailbox_address="fixture@example.invalid")
        calls = []
        def run(*args):
            calls.append(args)
            if args[:3] == ("--json", "imap", "search"):
                self.assertEqual(args,("--json","imap","search","-m","Inbox"))
                return {"uid_mode":True,"ids":[{"id":1},{"id":3},{"id":2}]}
            if args[:3] == ("--json", "imap", "fetch"):
                requested = [int(x) for x in args[-1].split(",")]
                self.assertEqual(args[:6],("--json","imap","fetch","-m","Inbox","--envelope"))
                return {"messages":[{"uid":uid,"envelope":{
                    "message_id":"<durable-anchor>" if uid==1 else f"<m{uid}>",
                    "from":["Fixture <sender@example.invalid>"],
                    "subject":" Subject ","in_reply_to":" <parent@example.invalid>",
                }} for uid in reversed(requested)]}
            if args[:5] == ("--backend","imap","--json","message","read"):
                self.assertEqual(args[5:7],("-m","Inbox"))
                if int(args[-1])==2:
                    return {"parts":[{"body":{"Text":" \u001cbody-2 "}},{"body":" extra "},
                                     {"body":{"Html":"ignored"}}],
                            "text_body":[0,True,-1,99],"html_body":[2]}
                self.assertEqual(int(args[-1]),3)
                return {"parts":[{"body":" "+HTML+" "}],"text_body":[0]}
            self.fail("unexpected synthetic invocation")
        reader._run = run
        messages,cursor=reader.poll("deleted-cursor",limit=10,known_message_ids={" <durable-anchor>"})
        self.assertEqual(cursor,"m3")
        self.assertEqual([m.message_id for m in messages],["m2","m3"])
        self.assertEqual((messages[0].fetch_id,messages[0].sender,messages[0].body,
                          messages[0].subject,messages[0].mailbox_address,messages[0].reply_to),
                         ("2","sender@example.invalid","body-2\n\nextra","Subject",
                          "fixture@example.invalid","parent@example.invalid"))
        self.assertEqual(messages[1].body,"First word\nsecond")
        self.assertEqual([args[-1] for args in calls],["Inbox","3","2,1","2","3"])
        parser=gmail._AccessibleHTMLText()
        parser.feed(HTML);parser.close()
        self.assertEqual("".join(parser._chunks),"\n First\u00a0  word \n\n second \n")

    def test_sanitized_legacy_command_failure(self):
        self.assertEqual(str(gmail.HimalayaCommandError(operation="fetch",reason="nonzero_exit",exit_code=7)),
                         "himalaya operation=fetch reason=nonzero_exit exit_code=7")


if __name__ == "__main__":
    unittest.main()
