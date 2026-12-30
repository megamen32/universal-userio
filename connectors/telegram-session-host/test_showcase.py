"""Birthday, stories and music of the account itself: shown once, read back, taken off."""
import base64
import hashlib

import pytest
import test_profile
from test_profile import JPEG, world  # noqa: F401  (a fixture)

BORN = dict(day=12, month=5, year=1997)
DATA = dict(data_base64=base64.b64encode(JPEG).decode(), sha256=hashlib.sha256(JPEG).hexdigest())
STORY = DATA | dict(mime_type='image/jpeg', caption='Утро', keep=True)
MUSIC = DATA | dict(mime_type='audio/mpeg', title='Song', performer='Band', seconds=61)
READS = ['get_own_stories', 'get_own_music']
WRITES = ['update_birthday', 'stories.sendStory', 'stories.deleteStories', 'account.saveMusic', 'account.unsaveMusic']


class Host(test_profile.Host):
    def __init__(self):
        super().__init__()
        self.born, self.stories, self.music = None, [], []

    def operation(self, method, args):
        if method not in READS + WRITES:
            answer = super().operation(method, args)
            if method == 'get_full_user':
                answer['full_user']['birthday'] = self.born
            return answer
        self.calls.append(method)
        if method == 'update_birthday':
            assert set(args) == {'day', 'month', 'year'}
            self.born = args if args['day'] else None
            return dict(accepted=True)
        if method == 'stories.sendStory':
            assert self.uploads.pop(args.pop('upload_handle')) == JPEG
            assert args.pop('mime_type') == 'image/jpeg' and args.pop('file_name') == 'story.jpeg'
            self.stories.append(dict(id=7, date=1, expires=2, kept=args.pop('keep'), **args))
            return dict(id=7, size=len(JPEG))
        if method == 'account.saveMusic':
            assert self.uploads.pop(args.pop('upload_handle')) == JPEG
            assert args.pop('mime_type') == 'audio/mpeg' and args.pop('file_name') == 'music.mp3'
            self.music.append(dict(id=2**62, **args))
            return dict(id=2**62, size=len(JPEG))
        if method == 'get_own_stories':
            return dict(stories=self.stories)
        if method == 'get_own_music':
            return dict(count=len(self.music), music=self.music)
        rows = self.stories if method == 'stories.deleteStories' else self.music
        gone = [row['id'] for row in rows if row['id'] in args['ids']]
        rows[:] = [row for row in rows if row['id'] not in gone]
        return dict(deleted=gone, not_deleted=[], missing=[n for n in args['ids'] if n not in gone])


@pytest.fixture(autouse=True)
def showcase(monkeypatch):
    monkeypatch.setattr(test_profile, 'Host', Host)
    monkeypatch.setattr(test_profile, 'METHODS', test_profile.METHODS + READS + WRITES)


def change(call, key, **what):
    return call('account_write', 'set_showcase', request_id=f'look-{key}-aaaaaaaaaa', confirm=True, **what)


def test_a_profile_is_dressed_and_undressed(world):  # noqa: F811
    host, call = world
    flags = call('account_read', 'flags')['flags']
    assert flags['own_showcase'] and flags['set_showcase']
    assert call('account_read', 'own_showcase')['result'] == {
        'showcase': dict(birthday=None, stories=[], music=[])}
    assert change(call, 1, birthday=BORN)['result']['showcase']['birthday'] == BORN
    story = change(call, 2, story=STORY)['result']
    assert story['ref'] == '7' and story['showcase']['stories'] == [
        dict(story_ref='7', date=1, expires=2, kept=True, caption='Утро')]
    assert change(call, 2, story=STORY)['result'] == story
    music = change(call, 3, music=MUSIC)['result']
    assert music['showcase']['music'] == [dict(music_ref=str(2**62), title='Song', performer='Band', seconds=61)]
    assert [host.calls.count(m) for m in WRITES] == [1, 1, 0, 1, 0]
    change(call, 4, remove_story_ref='7')
    change(call, 5, remove_music_ref=music['ref'])
    assert change(call, 6, remove_birthday=True)['result']['showcase'] == dict(birthday=None, stories=[], music=[])


def test_a_lost_answer_does_not_publish_a_second_story(world):  # noqa: F811
    host, call = world
    host.lose = 'stories.sendStory'
    assert not change(call, 1, story=STORY)['ok']
    assert change(call, 1, story=STORY)['result']['ref'] == '7'
    assert len(host.stories) == 1


@pytest.mark.parametrize('bad', [
    {}, dict(birthday=BORN, remove_birthday=True), dict(birthday=dict(day=1)), dict(remove_story_ref='x'),
    dict(story=STORY | dict(sha256='0' * 64)), dict(story=STORY | dict(mime_type='image/gif')),
    dict(music=MUSIC | dict(title=' ')), dict(music={k: v for k, v in MUSIC.items() if k != 'seconds'})])
def test_a_wrong_change_reaches_nobody(world, bad):  # noqa: F811
    host, call = world
    try:
        assert not change(call, 1, **bad)['ok']
    except ValueError:
        pass  # The tool's own schema refused it.
    assert not set(WRITES) & set(host.calls)


def test_a_change_needs_a_confirmation(world):  # noqa: F811
    host, call = world
    assert not call('account_write', 'set_showcase', request_id='look-9-aaaaaaaaaa', confirm=False, birthday=BORN)['ok']
    assert host.calls == []
