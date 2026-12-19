# binding-node-macro

把 VMZ 原生加注 crate 现有的 `#[napi]` 操作映射编译为 Node-API 回调与注册描述符。
只支持该加注实际使用的形态：自由函数、对象结构体、类结构体、类方法与工厂。

普通 Boost crate 不依赖本 crate。
