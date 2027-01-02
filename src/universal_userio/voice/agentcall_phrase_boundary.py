"""Selected existing phrase cut; original markup gate and renderer stay outside."""
import re
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_phrase_cut_for,
)


def _legacy_cut(text,first,final,protected):
    boundary=re.search(r'[.!?](?=\s)',text)
    cut=boundary.end() if boundary else 0
    early=0
    if first and not final:
        for count,word in enumerate(re.finditer(r'\S+\s+',text),1):
            candidate=word.start()+len(word[0].rstrip())
            if count>6 or candidate>45:break
            if count>=3 and candidate>=20 and not any(a<candidate<b for a,b in protected):
                early=candidate;break
    if early and (not cut or early<cut):cut=early
    if (not cut or cut>160) and len(text)>120:
        clause=re.search(r'[,;](?=\s)',text[60:160])
        cut=clause.end()+60 if clause else text.rfind(' ',60,120)
    return cut


def phrase_cut_selector():
    evaluate=configured_read_evaluator()
    if evaluate is None:return _legacy_cut
    choose=native_voice_phrase_cut_for(evaluate)
    if choose is None:raise CoreBindingError()
    def cut(text,first,final,protected):
        result=choose(text,first,final,protected)
        if type(result) is not int or not -1<=result<=len(text):raise CoreBindingError()
        return result
    return cut
