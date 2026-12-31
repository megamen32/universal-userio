"""Selected existing provider speech-segment normalization."""
import math
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_recognized_segments_for,
)

def _legacy_recognized_segments(value, offset, duration):
    if isinstance(value,str):value={'text':value}
    if not isinstance(value,dict) or not isinstance(value.get('text'),str):
        raise ValueError('STT text contract')
    if 'segments' not in value:
        # Preserve text-only responses, but never call their whole chunk a
        # speech interval or infer overlap from it.
        return [{'start':offset,'end':offset+duration,'text':value['text'].strip(),
                 'timingSource':'chunk'}] if value['text'].strip() else []
    items=value['segments']
    if not isinstance(items,list) or len(items)>1000:raise ValueError('STT segment capacity')
    result=[]
    for item in items:
        if not isinstance(item,dict) or not isinstance(item.get('text'),str):raise ValueError('STT segment text')
        begin,end=item.get('start'),item.get('end')
        if any(type(v) not in (int,float) or not math.isfinite(v) for v in (begin,end)):
            raise ValueError('STT segment timestamp')
        if not 0<=begin<min(end,duration) or end>duration+0.02:raise ValueError('STT segment outside audio')
        if item['text'].strip():result.append({'start':offset+begin,'end':offset+min(end,duration),
            'text':item['text'].strip(),'timingSource':'provider_segment'})
    if value['text'].strip() and not result:raise ValueError('STT text without timed segments')
    return result


def recognized_segments(value,offset,duration):
    evaluate=configured_read_evaluator()
    if evaluate is None:return _legacy_recognized_segments(value,offset,duration)
    projection=native_voice_recognized_segments_for(evaluate)
    if projection is None:raise CoreBindingError()
    return projection(value,offset,duration)
