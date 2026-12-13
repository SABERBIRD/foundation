import sys, numpy as np, onnx
from onnx import helper, TensorProto, numpy_helper
rng = np.random.default_rng(7)
def w(name, shape, scale=0.1):
    return numpy_helper.from_array((rng.standard_normal(shape)*scale).astype(np.float32), name)
inits = [w("c1", (16,3,3,3)), w("c2", (32,16,3,3)), w("c3", (64,32,3,3)),
         w("m1", (64,256), 0.05), w("m2", (256,64), 0.05),
         numpy_helper.from_array(np.array([1,64,1024], dtype=np.int64), "shape")]
nodes = [
 helper.make_node("Conv", ["x","c1"], ["a1"], strides=[2,2], pads=[1,1,1,1]),
 helper.make_node("Relu", ["a1"], ["r1"]),
 helper.make_node("Conv", ["r1","c2"], ["a2"], strides=[2,2], pads=[1,1,1,1]),
 helper.make_node("Relu", ["a2"], ["r2"]),
 helper.make_node("Conv", ["r2","c3"], ["a3"], strides=[2,2], pads=[1,1,1,1]),
 helper.make_node("Relu", ["a3"], ["r3"]),
 helper.make_node("Reshape", ["r3","shape"], ["f"]),
 helper.make_node("Transpose", ["f"], ["t"], perm=[0,2,1]),
 helper.make_node("MatMul", ["t","m1"], ["h"]),
 helper.make_node("Relu", ["h"], ["hr"]),
 helper.make_node("MatMul", ["hr","m2"], ["y"]),
]
g = helper.make_graph(nodes, "skrynia-bench",
    [helper.make_tensor_value_info("x", TensorProto.FLOAT, [1,3,256,256])],
    [helper.make_tensor_value_info("y", TensorProto.FLOAT, [1,1024,64])], inits)
m = helper.make_model(g, opset_imports=[helper.make_opsetid("", 13)], producer_name="skrynia")
m.ir_version = 8
onnx.checker.check_model(m)
onnx.save(m, sys.argv[1])
import onnxruntime as ort, time
s = ort.InferenceSession(sys.argv[1], providers=["CPUExecutionProvider"])
x = np.ones((1,3,256,256), np.float32)
s.run(None, {"x": x}); t=time.time()
for _ in range(10): y = s.run(None, {"x": x})[0]
print("ok", y.shape, float(y.sum()), (time.time()-t)/10*1000, "ms")
