"""Selected incoming media routing; no socket, recorder or code-entry authority."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_incoming_media_for,
)


class _LegacyIncomingMedia:
    def __init__(self,rates,resample):
        self.rates,self.resample=rates,resample
        self.archive_state=self.input_state=None

    def classify(self,kind):
        return 0 if kind==0 else self.rates.get(kind)

    def redact(self,pcm,rate,active):
        if not active:
            return pcm,None
        code=pcm if rate==8000 else self.resample(pcm,rate,8000,None)[0]
        return bytes(len(pcm)),code

    def partial(self,pcm,active):
        size=len(pcm)//2*2
        return bytes(size) if active else pcm[:size]

    def archive(self,pcm,rate,target):
        if rate==target:
            return pcm
        pcm,self.archive_state=self.resample(pcm,rate,target,self.archive_state)
        return pcm

    def recognition(self,pcm,rate):
        if rate==8000:
            return pcm
        pcm,self.input_state=self.resample(pcm,rate,8000,self.input_state)
        return pcm


class _NativeIncomingMedia:
    def __init__(self,native,rates):
        self.native,self.rates=native,rates

    def classify(self,kind):
        rate=self.native.classify(kind)
        expected=0 if kind==0 else self.rates.get(kind)
        if rate != expected or (rate is not None and type(rate) is not int):
            raise CoreBindingError()
        return rate

    def redact(self,pcm,rate,active):
        result=self.native.redact(bytes(pcm),rate,active)
        if (type(result) is not tuple or len(result)!=2 or type(result[0]) is not bytes
                or len(result[0])!=len(pcm)):
            raise CoreBindingError()
        clean,code=result
        if active:
            if any(clean) or type(code) is not bytes:
                raise CoreBindingError()
        elif clean!=pcm or code is not None:
            raise CoreBindingError()
        return result

    def partial(self,pcm,active):
        data=self.native.partial(bytes(pcm),active)
        size=len(pcm)//2*2
        if (type(data) is not bytes or len(data)!=size
                or (any(data) if active else data!=pcm[:size])):
            raise CoreBindingError()
        return data

    def archive(self,pcm,rate,target):
        data=self.native.archive(bytes(pcm),rate,target)
        if type(data) is not bytes:
            raise CoreBindingError()
        return data

    def recognition(self,pcm,rate):
        data=self.native.recognition(bytes(pcm),rate)
        if type(data) is not bytes:
            raise CoreBindingError()
        return data


def create_incoming_media(rates,resample):
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        return _LegacyIncomingMedia(rates,resample)
    factory=native_voice_incoming_media_for(evaluate)
    if factory is None:
        raise CoreBindingError()
    return _NativeIncomingMedia(factory(),rates)
