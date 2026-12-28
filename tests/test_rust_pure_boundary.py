"""Opt-in Rust architectural boundary lint, not a semantic purity proof."""
import importlib.util
from pathlib import Path

import pytest

ROOT=Path(__file__).resolve().parents[1]
SPEC=importlib.util.spec_from_file_location('rust_pure_boundary',ROOT/'tools/check_rust_purity.py')
checker=importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(checker)


MANIFEST={
    'modules/math.rs':{'module':'crate::math','kind':'pure'},
    'modules/model.rs':{'module':'crate::model','kind':'pure'},
    'modules/effects.rs':{'module':'crate::effects','kind':'effectful'},
}


def check(text):
    return checker.check(MANIFEST,{
        'modules/math.rs':text,
        'modules/model.rs':'pub struct Record { pub count: usize }',
        'modules/effects.rs':'pub fn now() { std::time::SystemTime::now(); }',
        'modules/unknown.rs':'fn not_classified() {}',
    })


def test_pure_calculation_uses_only_pure_dependency_and_comments_literals_are_ignored():
    result=check('''use core::{cmp::max, ops::Add};
use crate::model::Record;
// std::fs::read(); unsafe { panic!() }
/* nested /* std::net::TcpStream */ random::rng */
pub fn total(x: &Record, offset: usize) -> usize {
    let _s = r###"std::fs::open() static mut evil async"###;
    let _b = b"tokio::spawn";
    let _q = '\\'';
    max(x.count + offset, 1)
}''')
    assert result['ok'] and result['modules']['modules/math.rs']['status']=='pure_boundary_clear'
    assert result['modules']['modules/effects.rs']['status']=='effectful_declared'
    assert result['modules']['modules/unknown.rs']['status']=='unclassified'
    assert result['semantic_purity_proven'] is False


@pytest.mark.parametrize('code',[
    'use std::fs as innocent; fn f(){ innocent::read("x"); }',
    'fn f(){std::net::TcpStream::connect("x");}',
    'use std::{cmp::max, time::SystemTime}; fn f(){ SystemTime::now(); }',
    'use crate::effects::now; fn f(){now();}',
    'fn f(){crate::effects::now();}',
    'use super::effects as e; fn f(){e::now();}',
    'use rand::Rng; fn f(){}',
    'static mut GLOBAL: u8=0;',
    'async fn f(){}',
    'fn f(){unsafe { asm!("x"); }}',
    'fn f(){println!("x");}',
    'fn f(){include!("elsewhere.rs");}',
    'fn f(){unknown_macro!();}',
    'use crate::unknown::f;',
    'use std::collections::HashMap;',
    'use std::cmp::*;',
    '#[path="effectful.rs"] mod shadow;',
    '#[derive(unknown::Generate)] struct A;',
    'fn f(){r#std::fs::read("x");}',
    'fn f(){/* unfinished',
])
def test_forbidden_or_unreviewable_dependencies_fail_closed(code):
    result=check(code)
    assert not result['ok'],code
    assert result['modules']['modules/math.rs']['status']=='pure_boundary_violation'
    assert result['modules']['modules/math.rs']['violations']


def test_pure_manifest_missing_or_conflicting_module_does_not_count_as_pure():
    missing=checker.check(MANIFEST,{'modules/effects.rs':'fn f(){}'})
    assert not missing['ok']
    assert missing['modules']['modules/math.rs']['status']=='missing_declared_module'
    conflict=checker.check({'a.rs':{'module':'crate::same','kind':'pure'},
                            'b.rs':{'module':'crate::same','kind':'effectful'}},
                           {'a.rs':'fn f(){}','b.rs':'fn g(){}'})
    assert not conflict['ok']


def test_lifetimes_and_safe_derive_are_not_global_state_or_effectful_macro():
    result=check("#[derive(Clone, Debug)] struct X<'a> { text: &'a str }\nfn f<'a>(x: &'a str) -> &'a str { x }\nfn label() -> &'static str { \"x\" }")
    assert result['ok'],result


def test_undeclared_files_are_inventory_not_a_successful_purity_check():
    result=checker.check({}, {'looks_pure.rs':'fn add(a:u64,b:u64)->u64 { a+b }'})
    assert not result['ok'] and result['pure_modules_checked']==0
    assert result['unclassified_modules']==1
    assert result['modules']['looks_pure.rs']['status']=='unclassified'


def test_effectful_module_cannot_be_hidden_under_pure_prefix_or_grouped_alias():
    manifest={**MANIFEST,'modules/model/effect.rs':{'module':'crate::model::effect','kind':'effectful'}}
    data={'modules/math.rs':'use crate::model::{Record, effect::clock as c}; fn f(){c();}',
          'modules/model.rs':'struct Record;', 'modules/effects.rs':'fn now(){}',
          'modules/model/effect.rs':'fn clock(){}'}
    assert not checker.check(manifest,data)['ok']
