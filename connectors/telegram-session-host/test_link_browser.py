"""Loopback browser checks; optional screenshots contain only synthetic data."""
import os
from pathlib import Path
import shutil

import pytest
from link_world import running

playwright = pytest.importorskip('playwright.sync_api')


@pytest.fixture
def page():
    with playwright.sync_playwright() as pw:
        executable = shutil.which('google-chrome') or pw.chromium.executable_path
        if not Path(executable).exists():
            pytest.skip('Chrome is not installed')
        browser = pw.chromium.launch(executable_path=executable)
        try:
            yield browser.new_page()
        finally:
            browser.close()


@pytest.fixture
def world(tmp_path, monkeypatch):
    yield from running(tmp_path, monkeypatch)


def open_link(page, world):
    page.goto('about:blank')
    first = world.start()
    page.person = first['request_id']
    response = page.goto(world.origin + '/account-link/#' + first['link'].split('#')[1])
    return response.headers['content-security-policy']


def test_lost_claim_and_status(page, world):
    calls = []
    def lose_first(route):
        op = route.request.url.rsplit('/', 1)[-1]
        calls.append(op)
        if calls.count(op) == 1:
            route.abort()
        else:
            route.continue_()
    page.route('**/account-link/claim', lose_first)
    page.route('**/account-link/status', lose_first)
    policy = open_link(page, world)
    page.get_by_text('Нет связи, пробуем снова', exact=True).wait_for(timeout=3000)
    assert '#' in page.url
    page.locator('#consent').wait_for(timeout=5000)
    assert '#' not in page.url and calls.count('claim') == 2
    nonce = page.locator('style').evaluate('node => node.nonce')
    assert nonce and f"style-src 'nonce-{nonce}'" in policy
    page.get_by_text('Нет связи, пробуем снова', exact=True).wait_for(timeout=4000)
    page.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
    page.locator('#notice').filter(has_text='Нет связи').wait_for(state='hidden', timeout=900)
    assert calls.count('status') == 2


@pytest.mark.parametrize('width,scheme', [(390, 'light'), (1440, 'dark')])
def test_synthetic_login_screens(page, world, width, scheme):
    page.set_viewport_size({'width': width, 'height': 844 if width == 390 else 900})
    page.emulate_media(color_scheme=scheme)
    def capture(name, selector):
        page.locator(selector).wait_for(timeout=7000)
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        if directory := os.environ.get('LINK_SCREENSHOTS'):
            page.screenshot(path=Path(directory) / f'{name}-{width}.png', clip=page.evaluate('({x:0,y:0,width:innerWidth,height:document.documentElement.scrollHeight})'))
    open_link(page, world)
    capture('consent', '#consent')
    assert 'другом экране' in page.locator('main').inner_text()
    page.locator('#consent').click()
    login = world.until(lambda: world.logins.logins.get(page.person))
    login.update(state='waiting_scan', qr='tg://login?token=c3ludGhldGljLWRlbW9uc3RyYXRpb24tb25seQ',
                 qr_expires_at='2099-01-01T00:00:00Z')
    capture('qr', '#scan')
    assert 'Настройки → Устройства → Подключить устройство' in page.locator('main').inner_text()
    assert page.locator('#scan').bounding_box()['width'] >= 220
    page.route('**/account-link/status', lambda route: route.fulfill(status=503), times=1)
    page.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
    page.get_by_text('Нет связи, пробуем снова', exact=True).wait_for(timeout=2000)
    assert page.locator('#scan').is_visible()
    login.pop('qr')
    login.update(state='password_needed', hint=None, person=2)
    capture('password', 'input')
    page.locator('input').fill('fixture-wrong')
    page.locator('form button').click()
    capture('wrong-password', '#notice:has-text("Неверный пароль")')
    page.locator('input').fill('fixture-correct')
    page.locator('form button').click()
    capture('connected', '#revoke')
    assert page.locator('#notice').inner_text().startswith('Подключено')
