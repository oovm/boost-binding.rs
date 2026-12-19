# binding-node

Node-API 宿主的共享绑定层。只实现 VMZ 原生加注实际使用的稳定 C ABI 子集，
不引入 napi-rs / napi-sys 等外部封装库。

- `raw`：Node-API 函数声明；Unix 走宿主动态符号，Windows 通过 `GetProcAddress`
  从当前 Node 进程解析。
- 值与对象转换：字符串、布尔、数字、数组、对象、`Buffer`、`Option` 与派生对象。
- 类与模块注册：`#[napi]` 与 `#[napi(object)]` 兼容原 VMZ 映射层写法，
  构造、工厂、方法与模块导出由注册表统一挂载。
- 链接参数：`binding_node::build::setup()` 供消费 crate 的 `build.rs` 调用，
  负责 macOS `dynamic_lookup` 与 GNU `nodelete`。

## 边界

普通 Boost crate 不依赖本 crate；只有 Node 宿主加注 crate 才引用它。
