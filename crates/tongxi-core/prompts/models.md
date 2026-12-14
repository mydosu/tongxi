调研日期：未调研（出厂模板，使用前请先按「资源调研」更新）

各模型能力与成本定位（由主脑调研维护，用户亦可编辑）。订阅制线路（Claude、ChatGPT 账号）按 5 小时及周额度计；API 线路按 token 计费。可选模型 id 与实时额度以 hub_team 为准。

| 模型 | 能力 | 成本 | 适用场景 |
|---|---|---|---|
| Claude Fable 5.1 | 最强 | 极高 | 极难设计与排查，按需使用 |
| Claude Opus 5.5（opus） | 强 | 高 | 方案、疑难排查、关键审查、主脑 |
| Claude Sonnet 5.5（sonnet） | 中上 | 中 | 常规实现、中等排查 |
| Claude Haiku 5.5（haiku） | 中 | 极低 | 测试、构建、查日志、按明确方案编码 |
| GPT-6 Astra | 最强 | 极高 | 极难问题，按需使用 |
| GPT-6.1 Sol | 强 | 中 | 实现、排查、审查 |
| GPT-6 Luna | 中 | 极低 | 测试、构建、批量修改等执行任务 |
| DeepSeek V4.1 Flash | 中下 | 极低 | 简单修改、检索、整理 |
| Beam 1.0（reflection/beam:free） | 中下 | 免费 | 轻量查询与辅助任务 |
| Gemini 3.7 Flash | 中 | 低 | 简单实现、检索 |

仅 id 含 `:free` 或 `-free` 为免费模型（可能随时下线）；按 token 计费线路的 `credits_left_usd` 耗尽时，仅可使用免费模型。

思考强度（effort）亦分级：low/medium 响应快、成本低，适于常规执行；high 及以上更稳、成本高，适于复杂方案与疑难排查。
