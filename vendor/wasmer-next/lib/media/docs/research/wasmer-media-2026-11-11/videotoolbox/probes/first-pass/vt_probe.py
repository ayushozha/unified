import ctypes, ctypes.util
cf = ctypes.CDLL('/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation')
vt = ctypes.CDLL('/System/Library/Frameworks/VideoToolbox.framework/VideoToolbox')
def fourcc(s): return int.from_bytes(s.encode(), 'big')
vt.VTIsHardwareDecodeSupported.argtypes=[ctypes.c_uint32]; vt.VTIsHardwareDecodeSupported.restype=ctypes.c_ubyte
vt.VTRegisterSupplementalVideoDecoderIfAvailable.argtypes=[ctypes.c_uint32]; vt.VTRegisterSupplementalVideoDecoderIfAvailable.restype=None
for c in ['avc1','hvc1','muxa','dvh1','vp09','av01','mp4v','apcn','jpeg','vp08']:
    print('hw-decode before-register', c, bool(vt.VTIsHardwareDecodeSupported(fourcc(c))))
vt.VTRegisterSupplementalVideoDecoderIfAvailable(fourcc('vp09'))
vt.VTRegisterSupplementalVideoDecoderIfAvailable(fourcc('av01'))
for c in ['vp09','av01']:
    print('hw-decode after-register', c, bool(vt.VTIsHardwareDecodeSupported(fourcc(c))))
# encoder list
vt.VTCopyVideoEncoderList.argtypes=[ctypes.c_void_p, ctypes.POINTER(ctypes.c_void_p)]; vt.VTCopyVideoEncoderList.restype=ctypes.c_int32
arr = ctypes.c_void_p()
st = vt.VTCopyVideoEncoderList(None, ctypes.byref(arr))
cf.CFArrayGetCount.argtypes=[ctypes.c_void_p]; cf.CFArrayGetCount.restype=ctypes.c_long
cf.CFArrayGetValueAtIndex.argtypes=[ctypes.c_void_p, ctypes.c_long]; cf.CFArrayGetValueAtIndex.restype=ctypes.c_void_p
cf.CFDictionaryGetValue.argtypes=[ctypes.c_void_p, ctypes.c_void_p]; cf.CFDictionaryGetValue.restype=ctypes.c_void_p
cf.CFStringGetCString.argtypes=[ctypes.c_void_p, ctypes.c_char_p, ctypes.c_long, ctypes.c_uint32]; cf.CFStringGetCString.restype=ctypes.c_ubyte
cf.CFNumberGetValue.argtypes=[ctypes.c_void_p, ctypes.c_long, ctypes.c_void_p]; cf.CFBooleanGetValue.argtypes=[ctypes.c_void_p]; cf.CFBooleanGetValue.restype=ctypes.c_ubyte
def k(name): return ctypes.c_void_p.in_dll(vt, name)
def s(ref):
    if not ref: return None
    b = ctypes.create_string_buffer(256); cf.CFStringGetCString(ref, b, 256, 0x08000100); return b.value.decode()
print('encoder list status', st)
for i in range(cf.CFArrayGetCount(arr)):
    d = cf.CFArrayGetValueAtIndex(arr, i)
    ct = ctypes.c_int32(); n = cf.CFDictionaryGetValue(d, k('kVTVideoEncoderList_CodecType')); cf.CFNumberGetValue(n, 3, ctypes.byref(ct))
    hw = cf.CFDictionaryGetValue(d, k('kVTVideoEncoderList_IsHardwareAccelerated'))
    print('encoder', ct.value.to_bytes(4,'big').decode(errors='replace'), '|', s(cf.CFDictionaryGetValue(d, k('kVTVideoEncoderList_EncoderID'))), '| hw' if hw and cf.CFBooleanGetValue(hw) else '| sw')
