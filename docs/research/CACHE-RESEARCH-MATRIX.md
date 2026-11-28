# 缓存命中率调研矩阵（全量）
> 数据快照：`ghost-guest` GitHub Stars，抓取于 2026-11-22，共 **689** 个仓库。
> 生成方式：`gh api /users/ghost-guest/starred` 全量分页后落盘为 `starred.json`；本文件由同一份快照生成，可复现。
## 1. 分层方法
| 层 | 数量 | 判定 |
|---|---:|---|
| L0 全量 Stars | 689 | 用户 Stars 全量，不抽样 |
| L1 关键词候选 | 468 | 名称/描述/topics 命中 cache/context/harness/agent 等 |
| L2 精读候选 | 20 | 有明确 prefix/compaction/cache 机制或真实命中率数据 |
| L3 直接采用 | 6 | Reasonix / DeepSeek Harness / OpenHuman / Pi / Tianshu / Codewhale |

> 说明：L1 之外的仓库并非“没看”，而是主题是 UI、视频、交易、安全等，与缓存前缀无直接机制可搬。L1 全量清单在文末附录。

## 2. 精读结论（按可搬性排序）
| 项目 | 许可证 | Stars | 关键机制 | 证据文件 | 搬什么 |
|---|---|---:|---|---|---|
| `esengine/DeepSeek-Reasonix` | MIT | 36.1k | prefix shape + 归因 + mock 端到端命中测试 + compaction 投影/归档 | `internal/runtime/agent/cache_shape.go`、`cachehit_e2e_test.go`、`compact_projection.go`、`benchmarks/tool-surface-cache/README.md` | G/S/H/T 分层、尾部工具不伤前缀、fold 只在按字节稳定的新 prefix 上发生 |
| `deepseek-ai/deepseek-harness` | MIT | 285k | request-only session prefix；摘要请求复用原前缀；compaction 锚点 | `.agents/notes/archived/feature/2026-07-07-session-prefix.md`、`.../2026-07-21-compaction-summary-prefix-cache-reuse.md` | session prefix 放 system 之后、history 之前；绝不复用旧前缀给新请求 |
| `tinyhumansai/openhuman` | GPL-3.0 | 42.8k | cache layout 事件 + volatile 检测 + golden ModelRequest | `crates/openhuman-core/src/agent/tinyagents/observability/cache_layout.rs`、`scripts/debug/harness-cache-audit.mjs`、`prompt_cache_golden_tests.rs` | 把 prefix 变化当事件审计；golden 请求做回归门禁 |
| `earendil-works/pi` | MIT | 123k | cache warmer：按 TTL 90% 重放、maxTokens=1、idle 30min | `packages/ai/src/cache-warming.ts`、`packages/coding-agent/src/core/cache-warmer.ts` | 冷启动前预热全局前缀；按期望收益决定是否保活 |
| `anomalyco/opencode` | MIT | 228k | cache policy breakpoints + tool history 规范化 + session affinity | `packages/ai/src/cache-policy.ts`、`packages/ai/src/tool-history.ts`、`packages/opencode/src/session/llm/request.ts` | 工具结果成组、system 更新等 pending tool 完成后再插入 |
| `huiliyi37/Tianshu-harness` | Apache-2.0 | 1.4k | 99.3–99.6% 真实长会话；frozen/dynamic 分离；miss 归因链 | `docs/changelog/2026-06-01-cache-fixes.md`、`2026-07-07-v2.15-cache-regression-chain.md`、`src/prompt/cache-diagnostic.ts` | frozen user 快照不能按文本 key；prefix 截断必须单列原因 |
| `codewhale-hq/Codewhale` | MIT | 41.2k | 当前引擎；frozen system+tool catalog；append-only；context_update | `docs/CACHE.md`、`crates/engine/src/prompts.rs`、`runtime_threads/manager.rs` | 保留其稳定性纪律，改 system 分层 |
| `Menfre01/waveloom` | Apache-2.0 | - | 单调压缩 + 每消息只决策一次 + 保护最近 8K token | `docs/prefix-cache.md`、`pkg/compaction/compaction.go`、`pkg/session/context.go` | 压缩后的字节永不再变；snip 只能升级不能回退 |
| `usewhale/Whale`（已归档） | MIT | - | ImmutablePrefix + runtime block + cache_shape | `internal/memory/prefix.go`、`internal/memory/runtime.go`、`internal/agent/system_prompt.go` | immutable 与 runtime 分离，runtime memory 变化不触发 prefix drift |
| `openai/codex` | Apache-2.0 | 136k | prompt_cache_key 会话派生；MCP 工具不进 eager prefix | `codex-rs/core/tests/suite/prompt_cache_key.rs`、`scenarios_strict_3p_cache.rs` | session/thread id 派生的 cache key；动态 MCP catalog 走发现而非前缀 |
| `xixinw/DeepHitix` | - | - | system_and_3 cache_control；context engine 生命周期 | `agent/prompt_caching.py`、`context_engine.py` | 最多 4 个 breakpoint；上下文只在 session 边界 flush |
| `arthurfiorette/pi-episodes` | MIT | 15 | 按 episode fold；fork 继承父前缀 | README / 源码 | fold 频率低于 compaction；anchor 到 span 起点，miss 从 24K 降到 3K |
| `championswimmer/pi-context-prune` | - | 253 | 一批工具工作后只 prune 一次 | README | 不要每 tool turn 改写上下文 |
| `headroomlabs-ai/headroom` | Apache-2.0 | 80k | CacheAligner 只标记不改写；live-zone | README / 源码 | 冻结前缀字节不变，只压缩新字节 |
| `microsoft/TokenEconomizer` | - | 7.9k | 黑盒成本控制、经验驱动 | README | 用于对照：成本控制不能替代前缀治理 |
| `jack89-ML/docker-agent-cache-optimized-workflow` | - | - | 305 次调用 98.96% cache-read | README / 工作流 | 稳定 CONTEXT/PLAN/TASK 文件；动态数据永远尾部 |
| `PrimeIntellect-ai/prime-agent` | NOASSERTION | 22.9k | RLM 长任务 harness | README | 长任务上下文分层参考 |
| `vincemakes/kiso` | MIT | 97 | durability / extensions | `durability.md`、`extensions.md` | 日志纯函数与组提交，间接保护可重建前缀 |
| `affaan-m/ECC` | MIT | 308k | harness 性能优化系统 | README | 技能/记忆/安全分层参考 |
| `JuliusBrussee/caveman` | Apache-2.0 | 122k | token 压缩代理 | README | 只作为反例：压缩输出不等于前缀缓存 |

## 3. 机制对照：谁解决了哪一段
| 问题 | 最佳实现 | 做法 | 本项目采用 |
|---|---|---|---|
| 全局 prefix 跨会话共享 | DeepSeek Harness | request-only session prefix 放在 system 之后、history 之前 | ✅ 采用 |
| 工具目录不被 system 漂移带走 | Reasonix `tool-surface-cache` | 稳定工具在前，contextual 工具在后；尾部追加不损前缀 | ✅ 采用 |
| deferred 激活不破坏已缓存前缀 | Reasonix `tool-surface-cache` / Octet `CACHE_AUDIT.md` | 按首次激活顺序追加到 tools 尾部；确定性排序；插入点之后才作废 | ✅ 采用（V5.1：`ToolActivationCache.order`） |
| prefix 变化可归因 | Reasonix `CompareShape` / Tianshu `cache-diagnostic` | system/tools/body 分段 hash + miss reason | ✅ 采用 |
| 压缩不反复破坏前缀 | Waveloom / Reasonix | 单调压缩、每消息只决策一次、高水位才 fold | ✅ 采用（沿用引擎） |
| 冷启动预热 | Pi `cache-warmer` | TTL 90% 重放、maxTokens=1 | ✅ 采用 |
| 真实命中率门禁 | OpenHuman `harness-cache-audit.mjs` / Tianshu `verify-cache-hit-rate.ts` | 多轮真实请求 + 字节前缀断言 | ✅ 采用 |
| 会话级路由隔离 | OpenCode / Codex | session/thread 派生 affinity / prompt_cache_key | ✅ 已实现（次要手段） |

## 4. 明确不采用
- **换上游 / 切 provider / 依赖上游缓存能力**：用户明确否决，只能作为隔离兜底。
- **每轮压缩 / 每工具结果 prune**：Reasonix 与 pi-context-prune 均证明会反复击穿前缀。
- **把动态内容塞进 system 再靠“压缩”补救**：延迟成本更高，且会连带作废 tools。
- **自研摘要格式**：沿用 Codewhale 现有 compaction，只调整触发与投影。

## 5. 全量候选清单（L1）
按主题分组；`Stars` 为快照值。许可证缺失表示 API 未返回（多为无 LICENSE 或非代码仓库）。

### A. 路由/缓存/网关（42）
| Stars | 仓库 | 语言 | 许可证 | 描述 |
|---:|---|---|---|---|
| 159904 | `clash-verge-rev/clash-verge-rev` | TypeScript | GPL-3.0 | A modern GUI client based on Tauri, designed to run in Windows, macOS and Linux for tailored proxy experience |
| 122076 | `JuliusBrussee/caveman` | Go | Apache-2.0 | why use many token when few token do trick. Skill + local proxy for coding agents: shorter answers, smaller tool output, every original recoverable. |
| 87466 | `rtk-ai/rtk` | Rust | Apache-2.0 | CLI proxy that reduces LLM token consumption by 60-90% on common dev commands. Single Rust binary, zero dependencies |
| 80370 | `headroomlabs-ai/headroom` | Python | Apache-2.0 | Compress tool outputs, logs, files, and RAG chunks before they reach the LLM. 20% fewer tokens for coding agents, 60-95% fewer tokens for JSON, same answers. Li |
| 63690 | `BerriAI/litellm` | Python | NOASSERTION | The fastest, litest AI Gateway. Rust core with Python SDK. Call 100+ LLM APIs in OpenAI (or native) format with cost tracking, guardrails, load balancing, and l |
| 59212 | `router-for-me/CLIProxyAPI` | Go | MIT | Wrap Antigravity, ChatGPT Codex, Claude Code, Grok Build, Muse Code, Devin as an OpenAI/Gemini/Claude/Codex compatible API service, allowing you to enjoy the fr |
| 45071 | `zhaoxuya520/reverse-skill` | PowerShell | MIT | Reverse Engineering / Authorized Penetration Testing / Security Research Skill Router Pack AI-powered routing + On-demand toolchain bootstrapping + Self-evolvin |
| 38307 | `musistudio/claude-code-router` | TypeScript | MIT | One local control plane for every AI agent: route across models, fuse new capabilities, orchestrate tools, and stay fully in control. |
| 32730 | `decolua/9router` | JavaScript | MIT | Unlimited FREE AI coding. Connect Claude Code, Codex, Cursor, Cline, Copilot, Antigravity to FREE Claude/GPT/Gemini via 40+ providers. Auto-fallback, RTK -40% t |
| 8725 | `superdesigndev/treg` | Python | NOASSERTION | OpenRouter for agent tools. Join community here: https://discord.gg/6mQYYfFMAn |
| 7911 | `chenyme/grok2api` | Go | MIT | Multi-account API gateway for Grok Build, Grok Web, and Grok Console |
| 7244 | `tbphp/gpt-load` | Go | MIT | Self-hosted AI gateway for multi-channel, multi-credential setups — API keys and subscription accounts, scheduling, failover, request logs and usage. 自托管 AI 网关： |
| 5482 | `looplj/axonhub` | Go | Apache-2.0 | ⚡️ Open-source AI Gateway — Use any SDK to call 100+ LLMs. Built-in failover, load balancing, cost control & end-to-end tracing. |
| 4099 | `seakee/CPA-Manager-Plus` | Go | MIT | A self-hosted CPA / CLIProxyAPI management panel and AI gateway observability dashboard for requests, usage, cost, quota, failures, and account health. |
| 3898 | `Mouseww/anything-analyzer` | TypeScript | Apache-2.0 | 全能协议分析工具：浏览器抓包 + MITM 代理 + 指纹伪装 + AI 分析 + MCP Server 无缝对接 AI Agent/IDE   \|  All-in-one protocol analysis toolkit — built-in browser capture, MITM proxy, JS hoo |
| 3837 | `foryourhealth111-pixel/Vibe-Skills` | Python | Apache-2.0 | Intelligent Skill routing and workflow orchestration for AI agents — +21.12 pp reward, −29.6% tokens on SkillsBench with DeepSeekV4Flash-VE. |
| 3327 | `cita-777/metapi` | TypeScript | MIT | 把你在各处注册的 New API / One API / OneHub / DoneHub / Veloera / AnyRouter / Sub2API 等站点， 汇聚成 一个 API Key、一个入口，自动发现模型、智能路由、成本最优 |
| 2303 | `tdurieux/anonymous_github` | JavaScript | GPL-3.0 | Anonymous Github is a proxy server to support anonymous browsing of Github repositories for open-science code and data. |
| 1289 | `zyycn/codex-proxy-rs` | Rust | Apache-2.0 | 基于 Rust 的低风控、高性能、自托管多账号透明代理网关 |
| 1017 | `zn0wii/satelite-proxy` | Rust | Apache-2.0 | 轻量、好看的 sing-box / Xray / mihomo 桌面客户端。支持clash订阅导入, 规则分流、系统代理 / TUN，macOS 与 Windows 开箱即用。 |
| 969 | `lich0821/ccNexus` | Go | MIT | Intelligent API gateway for Claude Code and Codex CLI - rotate endpoints, monitor usage, and seamlessly integrate OpenAI, Gemini, and other platforms. |
| 946 | `ThinkWatchProject/ThinkWatch-Lite` | TypeScript | MIT | Local gateway for Claude Code, Codex and other AI clients on macOS, Windows and Linux: switch upstreams without touching clients, keep API keys from relays, cut |
| 748 | `sylearn/AIUsage` | Swift | Apache-2.0 | One dashboard to manage all your AI subscriptions — track quotas, costs, accounts, Claude Code proxy, and Codex proxy in one place. |
| 707 | `wanvfx/ProxyNodeHub` | C# | MIT | ProxyNodeHub 用于发现 GitHub 上活跃的免费节点仓库：分析活跃度、去重分散的节点、直接给出可用的订阅链接。点一次「搜索并分析」，剩下的梳理工作全部由它完成。 |
| 634 | `sunmiao4458/free-proxy-airport` | Python | - | Self-healing Clash free subscription generated by GitHub Actions. |
| 445 | `caidaoli/ccLoad` | Go | MIT | Self-hosted AI API gateway for Claude Code, Codex and Gemini: pool API keys and subscription accounts behind one endpoint with failover, protocol conversion and |
| 444 | `TokenFlux/TokenRouter` | Go | LGPL-3.0 | tokenrouter is the next generation llm gateway |
| 322 | `atopos31/llmio` | Go | MIT | Unified LLM gateway with weighted load balancing, observability & cost tracking. 统一的 LLM 网关，提供权重负载均衡、可观测性与费用追踪。 |
| 317 | `Yricky/proxycrab` | Rust | MIT | 面向开发者与 AI Agent 的开源流量调试工作台，让业务异常可筛选、调试修改可追溯、排查现场可分享。 |
| 296 | `taichuy/1flowbase` | Rust | Apache-2.0 | Build for agents — from the AI Gateway to the entire application stack. |
| 201 | `lovingfish/workbuddy-cliproxy` | Go | MIT | CLIProxyAPI plugin wrapping Tencent CodeBuddy (copilot.tencent.com) as an OpenAI/Anthropic-compatible provider. Clean-room rebuild of Sliverkiss/cpa-plugin. |
| 158 | `PAIArtCom/Clipal` | Go | - | Minimal LLM API reverse proxy for Claude Code, Codex CLI & Gemini CLI — YAML routing, hot reload, and automatic provider failover.  极简 LLM API 反向代理：面向 Claude Co |
| 156 | `WilliamWang1721/LightBridge` | Go | LGPL-3.0 | LightBridge is a reverse proxy platform primarily based on Sub2API, combined with various open-source projects.  It features a modular structure with a lightwei |
| 94 | `loks666/anyrouter-autolog` | Python | BSD-2-Clause | 🤖AnyRouter多账号签到。 |
| 68 | `GoJam11/LLMRelayService` | TypeScript | MIT |  |
| 59 | `ttimasdf/pi-provider-newapi` | TypeScript | MIT | pi provider extension for self-hosted NewAPI AI gateway — dynamic model discovery with cost calculation from ratio_config. 适用于自托管 NewAPI AI 网关的 pi 模型提供商扩展 — 支持基 |
| 51 | `smixs/pi-durable-telegram` | TypeScript | MIT | Always-on durable pi agent on your server that you talk to in Telegram. Survives crashes and restarts, keeps history in SQLite. pi-durable Telegram gateway. |
| 34 | `hellowind777/hellogrok` | Go | MIT | Cross-platform local proxy that makes Grok Build custom model channels work with common API formats, native Web tools, isolated authentication, and automatic co |
| 32 | `vimalinx/LocalRouter` | Go | AGPL-3.0 | Loopback-first universal API gateway for local AI Agents. |
| 28 | `tdwhere123/do-it` | JavaScript | MIT | Installable AI coding workflow for risk-based routing, scoped sub-agents, and evidence-backed completion. |
| 26 | `Qihuanxishini/pi-model-manager` | TypeScript | AGPL-3.0 | Manage Pi providers and models from a TUI with native models.json persistence, header profiles, proxy routing, and protocol compatibility. |
| 19 | `RebonAI/Rebon-Code` | Rust | Apache-2.0 | Another agent coding tool with auto mode, auto routing and more |

### B. 上下文/压缩/记忆（45）
| Stars | 仓库 | 语言 | 许可证 | 描述 |
|---:|---|---|---|---|
| 308655 | `affaan-m/ECC` | JavaScript | MIT | The agent harness performance optimization system. Skills, instincts, memory, security, and research-first development for Claude Code, Codex, Opencode, Cursor  |
| 78373 | `colbymchenry/codegraph` | TypeScript | MIT | Pre-indexed code knowledge graph, auto syncs on code changes, for Claude Code, Codex, Gemini, Cursor, OpenCode, AntiGravity, Kiro, CoPilot, and Hermes Agent — f |
| 62565 | `vectorize-io/hindsight` | Python | MIT | Hindsight: Agent Memory That Learns |
| 49020 | `DeusData/codebase-memory-mcp` | C | MIT | Local code intelligence for developers and AI agents. Connect code, docs and infrastructure in a persistent graph, with CBM Lens, MCP tools, agent integrations  |
| 42871 | `OpenBMB/VoxCPM` | Python | Apache-2.0 | VoxCPM2: Tokenizer-Free TTS for Multilingual Speech Generation, Creative Voice Design, and True-to-Life Cloning |
| 31094 | `TencentCloud/TencentDB-Agent-Memory` | TypeScript | NOASSERTION | TencentDB Agent Memory is a team-level memory hub for AI Agents — turning conversations, docs, and code into four reusable memory assets (Chat Memory, Skill, LL |
| 30531 | `rohitg00/agentmemory` | TypeScript | Apache-2.0 | #1 Persistent memory for AI coding agents based on real-world benchmarks |
| 19347 | `xerj-org/xerj` | Rust | Apache-2.0 | AI search engine and MCP server for bots and agents. One Rust binary indexes code, docs, logs, JSONL/CSV and PDFs for BM25 full-text, vector and hybrid search,  |
| 14441 | `lsdefine/GenericAgent` | Python | MIT | Self-evolving agent: grows skill tree from 3.3K-line seed, achieving full system control with 6x less token consumption |
| 13994 | `andrewyng/context-hub` | JavaScript | MIT |  |
| 12555 | `hangwin/mcp-chrome` | TypeScript | MIT | Chrome MCP Server is a Chrome extension-based Model Context Protocol (MCP) server that exposes your Chrome browser functionality to AI assistants like Claude, e |
| 7935 | `microsoft/TokenEconomizer` | Python | MIT | Experience-Driven Black-Box Cost Control for Coding Agents |
| 6879 | `liliMozi/openhanako` | TypeScript | Apache-2.0 | A personal AI agent with memory, personality, and autonomy. |
| 5555 | `breferrari/obsidian-mind` | TypeScript | MIT | A self-organizing Obsidian vault that gives AI coding agents persistent memory. |
| 3585 | `Asymptote-Labs/agent-beacon` | Go | MIT | The cross-harness, self-improving memory layer for AI agents. Join our community: https://discord.com/invite/zdNChS2fBu |
| 2892 | `aoci-spec/aoci-code` | Go | NOASSERTION | A persistent, Git-versioned map of your whole codebase and database schema that coding agents read before they touch anything. Local-first MCP server + CLI in G |
| 2614 | `88lin/workbuddy-auto-signin` | Python | MIT | 自动领取 WorkBuddy / Qoder CN 每日签到积分与成长中心全部奖励 —— Buddy 旅行礼物、派 Buddy、开盲盒、领任务、连登兑换、断登补签全覆盖。无需额外安装依赖，一句话让 AI 自动配好 Windows / macOS 定时任务，零 Token 静默运行。 |
| 2544 | `N1nEmAn/sapper-v2` | Python | MIT | The first fruit of the Nüwa tree — an autonomous AI pentest legion (634-team champion, 8h unattended, 1B tokens beat 4.5B). Not just a tool: evolvable by design |
| 2177 | `memorax-ai/memorax-code` | JavaScript | MIT | A memory plugin for AI coding that turns engineering experience, repository knowledge, and your way of working into memory that remains useful in future tasks. |
| 2091 | `Tencent-Hunyuan/Hy-Memory` | Python | NOASSERTION |  |
| 1946 | `changexbc/workbuddy-switch` | Rust | MIT | WorkBuddy、CodeBuddy  账号切换，支持积分到期监控、积分统计与 Token 统计，agent 状态悬浮窗。 |
| 1887 | `AMAP-ML/LongHorizon-Harness` | Python | MIT | The long-horizon computer-use harness. Run AI agents across desktop apps and the CLI for extended periods while preserving task state and making reliable progre |
| 1437 | `Dataojitori/nocturne_memory` | Python | MIT | A lightweight, rollbackable, and visual Long-Term Memory Server for MCP Agents. Say goodbye to Vector RAG and amnesia. Empower your AI with persistent, graph-li |
| 1251 | `Parcha-ai/agentrun` | JavaScript | Apache-2.0 | AgentRun is an open-source platform that supercharges your agents. It adds self-improvement, durable execution and a control plane on top of your favorite agent |
| 858 | `opensec-git/Pi-Bolt` | TypeScript | MIT | ⚡ Pi, the coding agent, compiled ahead of time to one native executable. 10× faster to start, 7× less CPU and 4.5× less memory than Pi on Node. Linux, macOS, Wi |
| 616 | `qybaihe/mu` | TypeScript | MIT | mu (μ): most of what a coding agent decides isn't code. mu hands 40 kinds of yes/no calls to a small model: fewer wasted tokens, fewer approvals on autopilot, f |
| 449 | `jonaslsaa/pi-optchat` | TypeScript | NOASSERTION | Persistent infinite memory with profiles, background agents, and conversation imports for Pi. |
| 428 | `grpcer/ownmem` | JavaScript | Apache-2.0 | Open-source, Git-native memory for AI coding agents — deterministic local recall for Claude Code, Codex, Cursor, Gemini CLI, and compatible tools. |
| 366 | `SammySnake-d/fast-context-mcp` | JavaScript | MIT | AI-driven semantic code search as an MCP tool — powered by Windsurf's reverse-engineered SWE-grep protocol |
| 315 | `Negai-ai/AgentClaw` | Python | Apache-2.0 | AgentClaw turns one-sentence ideas into reusable Claw capabilities. Build less boilerplate with declarative workflows, computer browser code file control, MCP,  |
| 276 | `murray17/rovai-ai` | Rust | MIT | Desktop and web workspace for lasting teams of coding agents, with shared conversations, task delegation, and collaborative memory. |
| 259 | `Ariestar/sivtr` | Rust | Apache-2.0 | A unified agent memory workspace for human and agent \| 一个统一的agent记忆工作空间 |
| 253 | `championswimmer/pi-context-prune` | TypeScript | - | Pi coding-agent extension for pruning tool-call trees |
| 246 | `huang-sh/PiX` | TypeScript | MPL-2.0 |  A non-linear AI agent workbench — session is a tree: branch anytime, and context follows the branch |
| 241 | `aeroxy/ast-bro` | Rust | MIT | A fast, AST-based code navigation toolkit that maps file shapes, public APIs, and call graphs across coding languages. Designed to help coding agents and humans |
| 133 | `kuliantnt/qq-maid-bot` | Rust | MIT | 轻量、自托管的多入口 AI Agent 机器人｜QQ 官方 / OneBot 11 / NapCat / 微信｜Rust｜Memory / RAG / Todo / Tool Calling |
| 58 | `AndrewNgo-ini/memoose` | Python | Apache-2.0 | A dual-path memory system for proactive agents. Facts and procedures in a local knowledge graph, exposed as a CLI, MCP tools and skills. No API key. |
| 53 | `linqiu919/better-context-engine` | Go | NOASSERTION | ACE-compatible code context retrieval engine: real-time codebase indexing and low-latency context for AI coding assistants |
| 45 | `Cleboost/codegraph-rs` | Rust | MIT | Blazing-fast, zero-overhead code knowledge graph for AI agents. Built in Rust for 100% local, instant indexing with minimal token footprint. |
| 27 | `chaterm/Token-Verifier` | Go | MIT | LLM API Quality & Fidelity Verification Framework |
| 17 | `linqiu919/bce-tool-rs` | Rust | GPL-3.0 | bce-tool: MCP client for Better Context Engine — codebase indexing, semantic search and prompt enhancement (fork of ace-tool-rs) |
| 15 | `arthurfiorette/pi-episodes` | TypeScript | MIT | Fold finished episodes out of pi's context, and recall, ask or fork them instead of compacting |
| 11 | `AndyForest/SoupNet` | TypeScript | NOASSERTION | Your taste and judgment, in every AI agent you use. Shared, append-only memory of a human's judgment calls - agents recipe-check via MCP or plain URLs. MIT, sel |
| 5 | `NJU-LINK/Solvita` | Python | MIT | Intelligent Competitive Programming Agent - LangGraph-based autonomous agent for solving Codeforces-style problems with trainable memory and sandboxed C++ execu |
| 3 | `zzycxz/fairpeer` | Go | MIT | Fairpeer 基于 Reasonix 二次开发，扩展为通用 AI 编程助手与办公自动化平台。内置 Word/Excel/PPT 自动化、RAG 知识库、智能记忆与截图答题，支持终端、桌面、API、IM 机器人全场景运行。 Fairpeer is forked from Reasonix, extended into |

### C. Harness/Agent 运行时（84）
| Stars | 仓库 | 语言 | 许可证 | 描述 |
|---:|---|---|---|---|
| 285363 | `deepseek-ai/deepseek-harness` | TypeScript | MIT | DeepSeek Harness: Everything is a Plugin. |
| 228507 | `anomalyco/opencode` | TypeScript | MIT | The open source coding agent. |
| 156312 | `farion1231/cc-switch` | Rust | MIT | A cross-platform desktop All-in-One assistant for Claude Code, Codex, OpenCode,DeepSeek Harness and more. Only official website: ccswitch.io |
| 136117 | `openai/codex` | Rust | Apache-2.0 | Lightweight coding agent that runs in your terminal |
| 128583 | `VoltAgent/awesome-design-md` | - | MIT | A collection of DESIGN.md files analysis by popular brand design systems. Drop one into your project and let coding agents generate a matching UI. |
| 123287 | `earendil-works/pi` | TypeScript | MIT | AI agent toolkit: unified LLM API, agent loop, TUI, coding agent CLI |
| 119681 | `addyosmani/agent-skills` | JavaScript | MIT | Production-grade engineering skills for AI coding agents. |
| 114771 | `pbakaus/impeccable` | Rust | Apache-2.0 | The design vocabulary for your coding agent. Steer with polish and bolder, review with critique and audit, catch AI slop before it ships. |
| 80722 | `shareAI-lab/learn-claude-code` | Python | MIT | Bash is all you need -  A nano claude code–like 「agent harness」, built from 0 to 1 |
| 61928 | `ayghri/i-have-adhd` | Python | MIT | A skill to stop your coding agent from burying the answer. ADHD-friendly output. |
| 52275 | `herdrdev/herdr` | Rust | Apache-2.0 | the runtime your coding agents live on |
| 42805 | `tinyhumansai/openhuman` | Rust | GPL-3.0 | The fastest, cheapest, most efficient open-source agent harness. Run more than 500 agents on a $10 VPS. |
| 41197 | `codewhale-hq/Codewhale` | Rust | MIT | An open-source coding agent for your terminal, written in Rust. It works with any model, can split one task across several agents, and every line of it is yours |
| 39631 | `can1357/oh-my-pi` | TypeScript | MIT | ⌥ Coding agent with the IDE wired in. Built by Stencil Labs. |
| 36083 | `esengine/DeepSeek-Reasonix` | Go | MIT | A reliable coding agent for complex software engineering tasks. |
| 27825 | `xai-org/grok-build` | Rust | Apache-2.0 | SpaceXAI's coding agent harness and TUI. Fullscreen, mouse interactive, extensible. |
| 25838 | `walkinglabs/learn-harness-engineering` | TypeScript | MIT | Harness engineering beginner tutorial, from 0 to 1 |
| 25399 | `awesome-dsh-plugin/awesome-dsh-plugin` | JavaScript | CC0-1.0 | A curated list of plugins for DeepSeek Harness (dsh) · DeepSeek Harness 插件精选列表 |
| 24745 | `google-research/harness2` | Python | Apache-2.0 |  |
| 24663 | `getpaseo/paseo` | TypeScript | NOASSERTION | Orchestrate multiple coding agents from desktop and mobile |
| 21988 | `1jehuang/jcode` | Rust | MIT | High performance coding agent harness written in Rust, built for heavy multi-agent dev workflows |
| 16233 | `HKUDS/OpenHarness` | Python | MIT | "OpenHarness: Open Agent Harness with a Built-in Personal Agent--Ohmo!" |
| 15759 | `yc-software/qm` | TypeScript | MIT | Multiplayer agent harness for teams |
| 15167 | `mindfold-ai/Trellis` | TypeScript | AGPL-3.0 | The best agent harness. |
| 13210 | `dsh-market/dsh-market` | TypeScript | MIT | The plugin market inside DeepSeek Harness — browse, search, one-click install · DSH 可视化插件市场 |
| 12161 | `adongwanai/AgentGuide` | MDX | CC-BY-4.0 | AI Agent 开发指南 \| Agent Harness \| 上下文工程 \| 高级 RAG \| MCP \| Agentic RL 强化学习 \| LangGraph 实战 \| 1.2 万+ 大模型面试题 \| 算法岗 / 开发岗求职 \| 转行大模型 |
| 10586 | `zhu1090093659/dsh-web` | TypeScript | Apache-2.0 | DeepSeek Harness (DSH) Web 插件聚合生态 · 万物皆插件，通过创意工坊分发｜｜DeepSeek Harness (DSH) Web Plugin Aggregation Ecosystem · Everything is a plugin, distributed via the Creati |
| 8952 | `openfilm/openfilm` | TypeScript | MIT | The open source AI video agent: turns any coding agent into a video agent, with editors to change anything it makes. |
| 8684 | `Fei2411/DS-Bot` | JavaScript | Apache-2.0 | A team of long-lived bots for DeepSeek Harness, with main bots, bot-to-bot messages and group chats. |
| 8361 | `agegr/pi-web` | TypeScript | MIT | Web UI for the pi coding agent |
| 8130 | `vastsa/PI-Desktop` | TypeScript | LGPL-3.0 | Local-first AI coding agent desktop: Electron + Rust host core + pi Agent Harness + user-installable plugins |
| 6801 | `rullerzhou-afk/clawd-on-desk` | JavaScript | AGPL-3.0 | A pixel desktop pet that watches Claude Code, Codex, Cursor & other AI coding agents — so you don't have to. |
| 6289 | `EverMind-AI/Raven` | Python | Apache-2.0 | The Harness of Harnesses • Super Agent: a trusted, persistent, self-evolving multi-agent ecosystem for all-domain collaboration. |
| 4104 | `openBitFun/OpenBitFun` | Rust | MIT | OpenBitFun combines a high-performance agent runtime written in Rust with a polished desktop application. It pairs the depth of a Code Agent with open, general- |
| 3951 | `vercel-labs/fx` | Zig | Apache-2.0 | Unix like coding agent |
| 3680 | `simplexai-labs/linger` | TypeScript | NOASSERTION | Linger is An Open-Source Personal Agent That Runs Fully on Your PC.  We aim to break Big Tech’s grip on AI by bringing powerful local AI to everyday computers t |
| 3631 | `SeemSeam/claude_codex_bridge` | Python | NOASSERTION | Visible multi-agent CLI workspace for mixing Codex, Claude, Gemini, Kimi, Qwen, Cursor, Copilot, Pi, OpenCode, and other AI coding agents |
| 3308 | `rpamis/comet` | JavaScript | MIT | Comet: agent skill harness for turning ideas into evaluated workflows |
| 3300 | `Prism-Shadow/penguin-harness` | TypeScript | Apache-2.0 | 🐧 Unified and Stable RSI Platform |
| 2988 | `cocoindex-io/cocoindex-code` | Python | Apache-2.0 | A super light-weight embedded code search engine CLI (AST based) that just works -  improves speed and efficiency for coding agent  🌟 Star if you like it! |
| 2665 | `badlogic/pi-skills` | JavaScript | MIT | Skills for pi coding agent (compatible with Claude Code and Codex CLI) |
| 2035 | `ZiChuanLan/agent-purge` | JavaScript | MIT | One persona, many coding agents. Replace or inject system prompts across codex, claude, opencode, grok, omp, hermes, pi, zcode - with a local web console. |
| 2003 | `Dicklesworthstone/pi_agent_rust` | Rust | NOASSERTION | High-performance AI coding agent CLI written in Rust with zero unsafe code |
| 1926 | `yologdev/yoyo-evolve` | Rust | MIT | A coding agent that evolves its own source, in public — 200 lines of Rust on day one, every commit since agent-written and tests-gated. |
| 1815 | `Pomerado/pomerado` | TypeScript | MIT | YC F26. Turn any website into an API / MCP in minutes. Open source core integration minting harness. MIT. |
| 1807 | `LodyAI/Lody` | TypeScript | Apache-2.0 | Share coding agents with your team on phone and desktop |
| 1483 | `converge-ai-labs/agent-foundation` | Python | Apache-2.0 | a13n - Build, run, and manage AI agents at scale on your own infrastructure. Open source, with a built-in harness, durable execution, multi-provider support, an |
| 1453 | `GanyuanRan/Aegis` | Python | MIT | Make AI coding agents architecture-aware: baseline-first, evidence-verified, drift-checked, and safe across long tasks. |
| 1364 | `huiliyi37/Tianshu-harness` | TypeScript | Apache-2.0 | 天枢harness是一个的终端编程智能体，它要回答的核心问题是：模型何以稳定地交付——目标不漂移、完成有证据、验证有闭环，不说"应该修好了"。为此它在模型与真实世界之间建立一层认知执行环境（CVM），把目标、状态、证据、资源、权限与终止条件从对话历史中外部化，由运行时持续管理。同时对deepseek v4极度优化。 |
| 999 | `Aryanutkarsh/SeeCode` | JavaScript | MIT | Animated, explorable diagrams for Claude and other coding agents, from a short JSON spec. |
| 888 | `MichaelKinsy/PiG` | Go | MIT | PiG (Pi in Go) is a faithful Go port of upstream Pi, the TypeScript codebase behind the Pi coding agent. It is a parity-bound translation, not a rewrite: upstre |
| 635 | `ZJU-REAL/HugAgentOS` | Python | NOASSERTION | HugAgentOS: the open-source Agent Harness that runs 24/7 |
| 575 | `Haleclipse/codex` | Rust | Apache-2.0 | Lightweight coding agent that runs in your terminal |
| 516 | `Cranot/roam-code` | Python | Apache-2.0 | Local codebase intelligence CLI + MCP server for AI coding agents: SQLite code graph, 28 languages, 288 commands, 259 MCP tools, change-safety gates, audit evid |
| 444 | `Wholiver/metis` | TypeScript | MIT | Metis is a coding agent that boosts AI/LLM coding performance by 50% QQ群: 801193315 |
| 340 | `fabric-runtime/pi-fabric` | TypeScript | MIT | A programmable tool and agent runtime for Pi |
| 314 | `Fanch-hui/codex-bridge` | Swift | Apache-2.0 | ChatGPT的MCP 桥接工具，赋予网页版ChatGPT本地读写能力，并将ChatGPT连接至本机codex、agy、dsh、opencode，作为大脑调用本机agent。Connect ChatGPT to local projects and coding agents via MCP. Run Codex, O |
| 283 | `0xfe-project/eta` | TypeScript | MIT | Eta is a self-contained 0-vendor multi-agent all-in-one endomorphic agent loop/runtime/harness/app. |
| 267 | `umacloud/umadev` | Rust | MIT | UmaDev: A coding agent that works like a real dev team, commanding the Claude Code / Codex / OpenCode you already use. |
| 241 | `skaft-software/octet` | Rust | MIT | fast rust coding agent, extensible in any language, multimodal inputs, deep provider integrations. |
| 184 | `zenghui-li/yuxi` | Python | MIT | 结合知识库、知识图谱管理的 多租户 Agent Harness 平台。 An agent harness that integrates a LightRAG knowledge base and knowledge graphs. Build with LangChain + Vue + FastAPI, suppo |
| 175 | `c4pt0r/pie` | Rust | MIT | Rust port of the pi agent harness — coding agent + LLM runtime stack |
| 166 | `J3n5en/EnsoCode` | TypeScript | AGPL-3.0 | One Developer. An Entire Fleet of Autonomous Coding Agents. Local-first desktop agent workbench built on Electron + pi. |
| 166 | `diodeme/Gold-Band` | Rust | AGPL-3.0 | Desktop app for harness engineering, loop engineering, graph engineering—and whatever comes next in local AI-agent workflows. |
| 161 | `imrj05/orbit` | Rust | Apache-2.0 | Orbit is a native desktop workbench for the pi coding agent — a chat-style GUI rendered entirely in Rust on GPUI, the GPU-accelerated UI framework Zed is built  |
| 148 | `mimimaster/piwin` | TypeScript | MIT | 基于pi的桌面端coding agent |
| 141 | `mileson/open-vibecoding` | JavaScript | MIT | 面向 Vibe Coding 的能力增强型协作框架（Harness），让 Vibe Coding 看得见，可审查、可学习、可进化。 |
| 97 | `vincemakes/kiso` | TypeScript | MIT | A durable agent harness: sessions that survive a crash or kill -9, approvals that persist, background tasks, sessions that start and message each other (preview |
| 88 | `aspectly-labs/Mikka` | TypeScript | AGPL-3.0 | Move your coding agents off your laptop. Mikka runs each task on its own isolated cloud machine, connects it with the agents on your computers, and sets everyth |
| 73 | `leonardcser/smelt` | Rust | MIT | A fast, Lua-scriptable coding agent for the terminal |
| 73 | `wangjc683/galley` | TypeScript | MIT | Less harness. More model. A lightweight local AI assistant. / 极简 harness 的本地全能 AI 助理。 |
| 65 | `blueberrycongee/wuu` | Go | MIT | Open-source BYOK AI coding agent with a desktop app, scriptable CLI, and built-in multi-agent orchestration. Written in Go. |
| 65 | `keakon/chord` | Go | MIT | A faster, cheaper, lighter terminal coding agent. |
| 58 | `Sakana-yuyu/deepseek-harness-desktop` | TypeScript | MIT | Rust构建的客户端，体积更小，更方便，Mac，win，linux已完成。 |
| 54 | `Stack-Cairn/K-brain` | Go | Apache-2.0 | Lightweight agent harness and TUI |
| 46 | `MarvekG/deepseek-harness-model-config` | JavaScript | MIT |  |
| 37 | `ningbainb/Dcode` | TypeScript | Apache-2.0 | Open-source AI coding desktop with DeepSeek Harness and private GitHub backups of uncommitted code. |
| 33 | `runmaotui/min-agent` | Python | MIT | An observable local Agent loop with controlled tools, permission gates, trace viewing, and history replay. |
| 29 | `LarchLiu/sessio` | TypeScript | - | A desktop workspace for coding agents: browse local session history, chat with agents live, and orchestrate multi-agent threads. |
| 16 | `testy-cool/pi-agent-portrait` | TypeScript | MIT | Animated pixel-art portrait for the pi coding agent. It reacts to thinking, tools, failures and idle time, and draws a custom character for each agent from a on |
| 11 | `bainianlaoyao/agent-loop-designer` | - | MIT | Design disciplined, platform-neutral agent loops as Markdown loop contracts. |
| 8 | `Sakana-yuyu/dsh-plugins` | JavaScript | - | DeepSeek Harness (DSH) 插件目录：官方包 + 社区插件按 GitHub stars 排名，GitHub Pages 可访问。 |
| 7 | `alaliqing/dsh-annotate` | JavaScript | MIT | Visual annotation plugin for DeepSeek Harness: select elements in local app previews and send structured UI feedback to your agent. |
| 1 | `ghost-guest/beneficial-coding-agent` | - | MIT | AI Agent 有益行为规范 — Beneficial Coding Agent Skill |

### D. 桌面/工作台（32）
| Stars | 仓库 | 语言 | 许可证 | 描述 |
|---:|---|---|---|---|
| 132511 | `stablyai/orca` | TypeScript | MIT | Orca lets you run a fleet of bots with your own subscription (e.g. Claude Code, Grok, Agy, Codex). Available on desktop, mobile and remote runtime. |
| 63924 | `tw93/Pake` | Rust | GPL-3.0 | Turn any website into a lightweight desktop app with one command, on macOS, Windows and Linux. |
| 26068 | `vercel-labs/agent-desktop` | Rust | Apache-2.0 | Computer use CLI for AI agents |
| 15514 | `NanmiCoder/cc-haha` | TypeScript | NOASSERTION | 本地优先的跨平台 Claude Code / AI Agent 桌面工作台：多 Agent 协作、Git Worktree、代码 Diff、技能市场、多模型、Computer Use、桌面宠物；支持微信、飞书、钉钉及 H5 等远程访问。 \| Local-first Claude Code / AI Agent des |
| 9530 | `Orkas-AI/Orkas` | JavaScript | MIT | Orkas is an open-source (MIT), local-first AI team for your desktop: a Commander turns your goal into to-dos and coordinates 16 built-in specialist agents plus  |
| 8170 | `shy3130/tick-stock-panel` | Python | MIT | TSP自托管、零运维的 A 股「自建策略 + 监控 + 回测」量化工作台  \| LLM能力驱使策略定制+个股分析+复盘 \| 自由接入第三方数据源与个性化扩展数据 \| 个人开源 |
| 7684 | `xingkongliang/skills-manager` | Rust | MIT | A lightweight desktop app to manage, sync, and organize AI agent skills across 50+ coding tools — Claude Code, Codex, Cursor, Copilot, Gemini CLI, and more. |
| 6707 | `ArcReel/ArcReel` | Python | AGPL-3.0 | AI Agent 驱动的开源可自部署视频工作台：将小说与剧本转为角色、场景、道具资产、分镜、视频和剪映草稿，支持跨镜头一致性、多供应商与费用追踪 \| Self-hosted AI video workspace for stories, storyboards and short-form video product |
| 6520 | `op7418/CodePilot` | TypeScript | NOASSERTION | A multi-model AI agent desktop client — connect any AI provider, extend with MCP & skills, control from your phone. Built with Electron + Next.js. |
| 6382 | `KunAgent/Kun` | TypeScript | NOASSERTION | Local-first AI agent workspace for coding, writing, design, research, and automation — one runtime for desktop GUI and TUI. |
| 4566 | `spacering-net/codeg` | Rust | Apache-2.0 | Collaborative multi-agent AI coding workspace: aggregate sessions from Claude Code, Codex, OpenCode, Pi, Grok Build, etc. Desktop app, self-hosted server, or Do |
| 3310 | `BytePioneer-AI/codex-host` | TypeScript | LGPL-3.0 | Run Pi and Claude Code directly in Codex Desktop. 在 Codex Desktop 中直接运行 Pi 和 Claude Code。 |
| 2272 | `Stack-Cairn/LiveAgent` | TypeScript | MIT | A fully functional AI Agent desktop client that supports Webui access and can be creatively customized and expanded! |
| 1386 | `LING71671/open-reverselab` | Python | Apache-2.0 | Open-source AI reverse-engineering workspace with a desktop app, red / blue / both analysis, parallel Goals, a security knowledge base, and MCP tools for Ghidra |
| 1349 | `chen0416ccc-cpu/codex-windows-fast-patch-skill` | PowerShell | - | 此skills用于指导智能体在 Windows 上恢复 Codex Desktop 升级后失效的本地补丁和能力开关。（Computer Use，插件，破限，codex强制汉化，fast mode，手机远控，会话消失等问题）支持每次使用前自动将skills更新到最新版。/These skills are designed |
| 1237 | `ayuayue/PiDeck` | TypeScript | MIT | PiDeck 是一个开源的桌面工作台，用于在本地项目目录中统一管理 PI \| DSH \| ACP Agent 会话，并支持导入 Codex、Claude 本地会话以便统一浏览和恢复。支持多项目工作区、会话历史、Git 集成、内置终端、模型配置和插件管理，基于 Electron 构建。 |
| 1103 | `simonlin1212/vibe-astock` | TypeScript | Apache-2.0 | Vibe AStock：A 股短线复盘与跟踪工作台 · 盯盘异动、情绪复盘（连板天梯、题材轮动、明日验证）、AI 复盘与周报、交易日志、盘前提醒，182 个数据端点。支持 Claude Code、Codex、WorkBuddy 订阅或任意模型 API。 \| A short-term trading review an |
| 780 | `useLexora/Lexora` | TypeScript | AGPL-3.0 | A self-evolved, sovereign desktop AI agent built for real-world action — beyond model wrappers and coding copilots. / 真实实践中自我演化的独立桌面 AI Agent。 |
| 681 | `BigPizzaV3/ClaudeMom` | JavaScript | AGPL-3.0 | 不用 Claude 账号！把 API Key 变成登录模式，Claude 桌面版全功能解锁（汉化 / 语音 / 电脑控制） |
| 570 | `wuxiran/cc-pane` | TypeScript | GPL-3.0 | Multi-instance split-pane manager for Claude Code — a cross-platform desktop app built with Tauri 2 |
| 453 | `kevinzhow/Rungic` | Python | - | AgentOS in your hand - An Android phone, a full Linux desktop computer, and an assistant that does the work for you. |
| 346 | `mingchen666/Reviva` | Python | - |  Local-first AI learning workspace — ask, note, review and create around your own materials. Wiki KB, Agents, Skills,   creation tools.Private NotebookLM Altern |
| 288 | `w01fb0ss/PiBot` | TypeScript | Apache-2.0 | Open-source, local-first AI agent team for your desktop: multi-agent group chats, computer use, browser, MCP, routines and approvals. macOS, Windows, Linux + An |
| 142 | `RZfive/WorldBase` | Rust | Apache-2.0 | Local-first AI agent platform: generate, run & manage full web apps from natural language. Desktop / Mobile / CLI, one Rust core. |
| 129 | `dhdbv-cbs/genericagent-launcher` | Python | MIT | Desktop launcher for GenericAgent on Windows |
| 115 | `ReJeCtAll/ExpertTeam-Codex` | Shell | MIT | 一套可直接安装到 ~/.codex 的专家配置，面向 Codex CLI / Codex App 桌面版的 Skill 调用方式 提供 3 个专家团、3 个单专家与 1 个总路由入口。 |
| 59 | `X-T-E-R/kiki` | TypeScript | MIT | Open-source multi-model AI agent workbench (Desktop GUI, TUI & Web) — dispatch subagents across Claude, GPT, Gemini & Kimi, bridge WeChat/QQ, and run locally. |
| 58 | `ChuxinNeko/NekoCodeDesktop` | TypeScript | - | 基于pi内核的桌面端编码Agent |
| 33 | `GrenAnHao/Pi-GrenAgent` | TypeScript | - | 本地优先的桌面 AI 编码 Agent，基于 Pi 运行时与 Tauri 2 有问题交流群:383410179 |
| 31 | `adirh3/Lumi` | C# | MIT | The open-source agent for your desktop. Works with the AI you already have: GitHub Copilot, ChatGPT, API keys or local models. Native on Windows, macOS and Linu |
| 28 | `hchcx/manage-my-skills` | TypeScript | - | 跨平台的 AI Agent Skills 统一管理与安全同步工作台。支持 Windows & macOS，完美适配 Claude Code, Cursor, Windsurf, Zed, Trae, Codex 等 20+ 工具，提供极速 Git 缓存更新检查与安全重命名备份机制。 |
| 1 | `ghost-guest/hiq` | Go | MIT | hiq是一个AI编码办公的agent桌面版助手工具 |

### E. Prompt/Skill/评测（62）
| Stars | 仓库 | 语言 | 许可证 | 描述 |
|---:|---|---|---|---|
| 330102 | `mattpocock/skills` | Shell | MIT | Skills for Real Engineers. Straight from my .agents directory. |
| 235017 | `multica-ai/andrej-karpathy-skills` | - | - | A single CLAUDE.md file to improve Claude Code behavior, derived from Andrej Karpathy's observations on LLM coding pitfalls. |
| 198759 | `anthropics/skills` | Python | - | Public repository for Agent Skills |
| 152681 | `nextlevelbuilder/ui-ux-pro-max-skill` | Python | MIT | An AI skill that provides design intelligence for building professional UI/UX across multiple platforms. |
| 151803 | `Graphify-Labs/graphify` | Python | Apache-2.0 | Turn any codebase, with its docs, SQL schemas, configs, and PDFs, into a queryable knowledge graph. A /graphify skill for Claude Code, Cursor, Codex, and Gemini |
| 98700 | `tt-a1i/archify` | JavaScript | Apache-2.0 | Turn any idea, plan, or codebase into a beautiful interactive diagram. An agent skill for Claude Code, Codex, and more. |
| 82272 | `OpenMontageInc/OpenMontage` | Python | AGPL-3.0 | World's first open-source, agentic video production system. 12 production pipelines, 100+ tools, 700+ agent skill and production-knowledge files. Turn your AI c |
| 53418 | `obsidianmd/obsidian-skills` | Shell | MIT | Teach your agent to use Obsidian and open formats including Markdown, Bases, JSON Canvas. |
| 30355 | `alchaincyf/huashu-design` | HTML | MIT | Huashu Design 3.4 · 在 agent 里打一句话，拿回能交付的设计：网页 / App 原型 / App Store 宣传图 / 小红书图文 / 可编辑 PPTX / 动画 / 信息图 · 六个候选挑三个方向 · 92 种带样张的风格库 · 该是图的地方放真图 · HTML-native design  |
| 30250 | `op7418/guizang-ppt-skill` | HTML | AGPL-3.0 | AI-agent Skill for generating polished HTML slide decks: editorial magazine and Swiss layouts, image prompts, social covers, and a WebGL/low-power presentation  |
| 27536 | `promptfoo/promptfoo` | TypeScript | MIT | Test your prompts, agents, and RAGs. Red teaming/pentesting/vulnerability scanning for AI. Compare performance of GPT, Claude, Gemini, DeepSeek, and more. Simpl |
| 23539 | `op7418/Humanizer-zh` | Python | MIT | Humanizer 的汉化版本，Claude Code Skills，旨在消除文本中 AI 生成的痕迹。 |
| 19180 | `microsoft/SkillOpt` | Python | MIT | SkillOpt is a text-space optimizer that trains reusable natural-language skills for frozen LLM agents through trajectory-driven edits, validation-gated updates, |
| 10605 | `janestreet/agent_skills` | - | MIT | Agent skills |
| 10293 | `Jakeschincariol/replica-skill` | Python | MIT | Eleven free Claude skills that clone any app: reverse-engineer it, rebuild it, test it for bugs, then fix what its users hate. Free, MIT. |
| 9465 | `eze-is/web-access` | JavaScript | - | 给你的本机 Agent（如 Claude Code、Grok Bot 等）装上完整联网能力的 Skill：三层通道调度 + 浏览器 CDP + 并行分治，自动积累站点经验，不断优化联网效率 |
| 8249 | `OpenCoworkAI/open-codesign` | TypeScript | MIT | Open-source Claude Design alternative. One-click import your Claude Code / Codex API key. Prompt → prototype / slides / PDF. Multi-model (Claude, GPT, Gemini, K |
| 7719 | `xerrors/Yuxi` | Python | MIT | 可私有部署的多租户知识智能体平台：统一 RAG、知识图谱、多智能体、MCP/Skills、沙盒与权限管理。Yuxi = Cloud Agents + Knowledge RAG, Self-hosted knowledge agent platform for RAG, knowledge graphs and mul |
| 7315 | `ZSeven-W/openpencil` | Rust | MIT | The world's first open-source AI-native vector design tool and the first to feature concurrent Agent Teams. Design-as-Code. Turn prompts into UI directly on the |
| 6914 | `anysearch-ai/anysearch-skill` | Python | Apache-2.0 | Unified real-time search engine skill for AI agents. Supports general web search, vertical domain search, parallel batch search, and full-page content extractio |
| 6598 | `QingYunA/answer-me-with-html` | JavaScript | MIT | Answer me with HTML — an agent skill that answers hard questions with a one-page HTML you can actually read. 让 AI Agent 用一页 HTML 回答复杂问题。 |
| 4814 | `Jia-Ethan/codex-keysmith` | Python | MIT | Versioned Codex instruction deployment with preview, ownership manifests, hook isolation, scenario evaluation, and recovery. |
| 4768 | `FareedKhan-dev/all-agentic-architectures` | Jupyter Notebook | MIT | 35 production-grade agentic AI architectures (Reflexion, LATS, GraphRAG, MemGPT, Voyager, BrowserAgent, ...) — a Python library and runnable textbook with multi |
| 4438 | `isjiamu/gzh-design-skill` | HTML | NOASSERTION | 把 Markdown 一键排成可直接粘进公众号编辑器的精致 HTML —— 6 套精选主题 + 主题生成器 + 双关卡校验。An AI-agent skill that turns Markdown into paste-ready WeChat article HTML. |
| 4436 | `ombharatiya/ai-system-design-guide` | - | MIT | AI system design guide for engineers building production AI systems and evals. |
| 4428 | `aicodeking/leanrea` | Python | MIT | One 8 KB skill that replaces REA (Reverse Engineer Anything): plain CLI tools, no MCP. Benchmarked: 38% faster, 35% cheaper. |
| 4341 | `JoasASantos/REA-Prompts` | Batchfile | MIT | REAP - Prompts for you to use REA (Reverse Engineer Anything), get the most out of it, and clone or break down any program |
| 3913 | `samber/cc-skills-golang` | Go | MIT | 🧑‍🎨 A collection of Golang agentic skills that works |
| 3835 | `oil-oil/oil-ui` | Python | MIT | UI design skill for Claude Code, Codex and other AI agents: explore distinct directions, compare them side by side, refine against real screenshots. 给 AI Agent  |
| 3762 | `ljagiello/ctf-skills` | Python | MIT | Agent skills for solving CTF challenges - web exploitation, binary pwn, crypto, reverse engineering, forensics, OSINT, and more |
| 3316 | `NarratorAI-Studio/narrator-ai-cli-skill` | - | MIT | AI 解说大师 — Agent skill；封装 narrator-ai-cli 供 Claude/Codex 等工具调用 |
| 2788 | `Astro-Han/karpathy-llm-wiki` | Python | MIT | Agent Skills-compatible LLM wiki for Claude Code, Cursor, and Codex. Build a Karpathy-style knowledge base from raw sources, citations, and linting. |
| 2677 | `yaklang/hack-skills` | CSS | MIT | Helping AI Agent become an awesome practical hacker! |
| 2271 | `angusdevgo/Seep-Reverse-Lab` | Lua | GPL-3.0 | Agent-Native multi-platform reverse engineering and CWE-602 client-side authorization audit workbench. |
| 1593 | `Zleap-AI/SAG-Wiki` | Rust | MIT | A lightweight knowledge base for people and agents, with ultra fast indexing and most precise retrieval. |
| 1517 | `alexgaoth/awesome-reverse-engineered` | Python | MIT | Don't reverse engineer it twice. 17,000+ open-source tools built by reverse engineering closed apps, APIs, devices, protocols, file formats, games and AI tools. |
| 1458 | `zjunlp/SkillNet` | Python | MIT | Create, Evaluate, and Connect AI Skills |
| 1067 | `YangYuHou/github-skill-forge` | Python | - | 一个"制造技能的技能"。这个工具自动化了将任意 GitHub 仓库转换为标准化技能的全过程，是扩展 AI Agent 能力的核心工具。 |
| 943 | `1EchA/how-to-vibecoding` | - | MIT | Vibecoding 系列教程：从环境搭建到多智能体协作，涵盖 MCP、Skills、Agent 分工治理 |
| 911 | `dualface/ste-zh` | - | MIT | Agent skill: 按 ASD-STE100 (Simplified Technical English) 原则用中文向用户汇报结果 |
| 877 | `ythx-101/live-panel-skill` | JavaScript | MIT | Agent skill + renderer: turn one JSON config (or an Excalidraw file) into an animated architecture diagram — terminal-style live panel or pastel infographic — a |
| 773 | `dongshuyan/compass-skills` | Python | MIT | 司南：个性化 AI 任务总控 Skills 系统 /COMPASS: Personal Alignment Skills OS for AI Agents |
| 708 | `poteto/noodle` | Go | MIT | Orchestrate agents using skills |
| 685 | `wuyoscar/jev-skill` | Python | MIT | An awesome collection of Jev use cases, workflows, and agent skills. |
| 594 | `Masriyan/Claude-Code-CyberSecurity-Skill` | Python | NOASSERTION | 22 production-quality Claude Code Skills for cybersecurity professionals , covering offensive security, defensive operations, reverse engineering, threat huntin |
| 541 | `SourceWeft/SourceWeft` | TypeScript | NOASSERTION | Open-source, self-hostable alternative to ChatGPT and NotebookLM — agents, skills, MCP, and cited knowledge in one AI workstation. Your models, your infrastruct |
| 488 | `JuneYaooo/teacher-to-skills` | Python | Apache-2.0 | Distill your teacher into a source-backed Skill that teaches you until you can work on your own. |
| 439 | `Jia-Ethan/pavedpath-code` | - | MIT | PavedPath Code: reusable Skill for finding proven implementation paths from GitHub and open-source evidence |
| 431 | `Yacey/agnes-ai-generation-skill` | Python | MIT | Agent Skill for Agnes AI text, image, and video generation APIs. |
| 317 | `lj1270998580-crypto/Agnes-help-skill` | HTML | - | Agnes AI 全模态 API 非官方帮助中心：完整 API 文档 + 通用支持 Skill。已同步 Agnes 3.0 Flash（512K 上下文 / 65,536 输出 / 三端点 / Thinking）与 Image 2.5 Flash，覆盖文本、图像、视频模型接入，适配 Claude Code、Codex、 |
| 299 | `openvetta/open-vetta` | TypeScript | Apache-2.0 | Open-source, local-first AI agent for coding and real work. BYOK models, MCP, skills, plugins, workflows, and private knowledge bases. |
| 250 | `aronhy/marketing-skill-hub` | Shell | NOASSERTION | 海外营销 Agent Skills (EN + 中文) for Claude, Codex & Cursor: Meta / Google / TikTok ads, multi-angle ad copy, UGC video teardown, campaign reviews, cold email & 开发信, |
| 166 | `NiceEval/NiceEval` | TypeScript | - | build eval for your agent in 10 mins |
| 163 | `ifiokjr/monopi` | TypeScript | MIT | One-click setup for pi-coding-agent — extensions, themes, prompts, skills, and ant-colony swarm. Like oh-my-zsh for pi. |
| 90 | `study8677/architecture-copilot` | Python | MIT | 🧭 给 Claude Code / Cursor / Codex 用的『架构副驾』skill —— 开新项目时用持续深度提问引导你在写代码前想清楚架构(产出架构图 / ADR / 演进路线)。知识源自 awesome-architecture。中英双语。 |
| 87 | `mackt/pi-language-tutor` | TypeScript | MIT | Learn a foreign language while you code — a pi extension that reviews your prompts for spelling, grammar, and natural phrasing, and renders agent replies as bil |
| 65 | `NitroRCr/gread` | TypeScript | Apache-2.0 | One Skill for all repos. Give your agent access to the source code and docs of all open-source libraries |
| 31 | `chenweil/skillcaddy` | JavaScript | MIT | Local AI Skills central library with per-project symlink enablement. One AISkills  folder holds every skill source; symlink on demand into any project's .agents |
| 28 | `a0yark/patch-devin` | Python | MIT | Devin CLI equal-length system-prompt patcher (chisel / devin.exe) |
| 27 | `Lynricsy/HyperSkills` | Python | MIT | 整合型 Agent Skill 集合：一个技术生态或一类任务 = 一个 skill，581 条上游精编重写合成，仓库型来源固定 commit。 |
| 21 | `joeseesun/qiaomu-send2kindle` | JavaScript | GPL-3.0 | 将电子书通过 Wi-Fi 无线发送到已越狱并已配对的 Kindle，兼容 KOReader 与 Kindle 原生接收端。用户说“下载《书名》并发到 Kindle”“把这本 EPUB 传到 Kindle”“Send this ebook to Kindle”或点名 qiaomu-send2kindle 时使用。需要找书 |
| 9 | `X-T-E-R/assay` | TypeScript | MIT | Study many. Build your own. A CLI workbench for evaluating external frameworks and absorbing what proves out into your own systems — with evidence and decisions |

### F. 其他相关（203）
| Stars | 仓库 | 语言 | 许可证 | 描述 |
|---:|---|---|---|---|
| 473471 | `morluto/rea` | TypeScript | MIT | Reverse engineer anything with agents, from app behavior down to native binaries. |
| 265315 | `NousResearch/hermes-agent` | Python | MIT | The agent that grows with you |
| 196656 | `DietrichGebert/ponytail` | JavaScript | MIT | Makes your AI agent think like the laziest senior dev in the room. The best code is the code you never wrote. |
| 169757 | `msitarzewski/agency-agents` | Shell | MIT | A complete AI agency at your fingertips - From frontend wizards to Reddit community ninjas, from whimsy injectors to reality checkers. Each agent is a specializ |
| 142330 | `garrytan/gstack` | TypeScript | MIT | Use Garry Tan's exact Claude Code setup: 23 opinionated tools that serve as CEO, Designer, Eng Manager, Release Manager, Doc Engineer, and QA |
| 121735 | `browser-use/browser-use` | Python | MIT | Open-source Python library for AI browser agents, plus Browser Use Cloud: stealth browsers and a hosted agent API. |
| 121169 | `2dust/v2rayN` | C# | GPL-3.0 | A GUI client for Windows, Linux and macOS, support Xray and sing-box and others |
| 115812 | `paperclipai/paperclip` | TypeScript | MIT | The open-source app everyone uses to manage agents at work |
| 113895 | `Panniantong/Agent-Reach` | Python | MIT | Give your AI agent eyes to see the entire internet. Read & search Twitter, Reddit, YouTube, GitHub, Bilibili, XiaoHongShu — one CLI, zero API fees. |
| 108912 | `nexu-io/open-design` | TypeScript | Apache-2.0 | The 1st Collaborative AI Design Agent Workspace. Local-first and open source. Create motion, prototypes, websites, apps, dashboards, presentations, images, and  |
| 93611 | `Egonex-AI/Understand-Anything` | TypeScript | MIT | Graphs that teach > graphs that impress. Turn any code into an interactive knowledge graph you can explore, search, and ask questions about. Works with Claude C |
| 83632 | `Ebony-Vinyl/dsh-our-free-model` | JavaScript | NOASSERTION | 在 dsh 里装上这个插件即可，无需登录、注册或填 API Key，就能使用包括 DeepSeek V4.1 Flash、Kimi K3 在内的前沿模型——完全免费，不限量。 All you do is install this plugin in dsh: no login, no sign-up, no API k |
| 80745 | `microsoft/ai-agents-for-beginners` | Jupyter Notebook | MIT | 18 Lessons to Get Started Building AI Agents |
| 79805 | `rohitg00/ai-engineering-from-scratch` | Python | MIT | Learn AI Engineering! Learn it. Build it. Ship it for others. |
| 79203 | `hugohe3/ppt-master` | Python | MIT | AI turns documents or topics into real, native PowerPoint decks—with native shapes, transitions and animations, data-backed charts and tables on demand, audio n |
| 73678 | `ZhuLinsen/daily_stock_analysis` | Python | MIT | LLM 驱动的多市场股票智能分析系统：多源行情、实时新闻、决策看板与自动推送，支持零成本定时运行。  LLM-powered multi-market stock analysis system with multi-source market data, real-time news, decision dashbo |
| 68399 | `jingyaogong/minimind` | Python | Apache-2.0 | 🧠 两小时从 0 训出你的 64M 大模型。Train your own 64M LLM from scratch in 2 hours. |
| 62429 | `HKUDS/CLI-Anything` | Python | Apache-2.0 | "CLI-Anything: Making ALL Software Agent-Native" -- CLI-Hub: https://clianything.cc/ |
| 61491 | `HKUDS/DeepTutor` | Python | Apache-2.0 | DeepTutor: Lifelong Personalized Tutoring. https://deeptutor.info/. |
| 60959 | `Lordog/dive-into-llms` | Jupyter Notebook | - | 《动手学大模型Dive into LLMs》系列编程实践教程 |
| 59060 | `bojieli/ai-agent-book` | Python | Apache-2.0 | 《深入理解 AI Agent：设计原理与工程实践》（李博杰 著）开源主仓库：全书正文、编译版 PDF 与按章配套代码 |
| 56865 | `aaif-goose/goose` | Rust | Apache-2.0 | an open source, extensible AI agent that goes beyond code suggestions - install, execute, edit, and test with any LLM |
| 55266 | `alibaba/open-code-review` | Go | Apache-2.0 | Secure, fast, efficient, battle-tested at Alibaba's scale. Hybrid architecture code review tool: deterministic pipelines + LLM Agent, precise line-level comment |
| 52813 | `JustVugg/colibri` | C | Apache-2.0 | A hierarchical inference engine for frontier MoE models: hot experts on the GPU (CUDA, Vulkan), warm ones in RAM, cold ones streamed from NVMe. Written in C, ru |
| 50266 | `HKUDS/nanobot` | Python | MIT | Your lightweight open-source personal agent. |
| 47500 | `luongnv89/claude-howto` | Python | MIT | A visual, example-driven guide to Claude Code — from basic concepts to advanced agents, with copy-paste templates that bring immediate value. |
| 46726 | `Niko1221/Strata` | C++ | MIT | Qwen3.8-Flash-Next on any consumer hardware: one-click install for Windows / Linux. Strata inference engine, OpenAI/Anthropic API on localhost, optional image i |
| 46433 | `Wei-Shaw/sub2api` | Go | LGPL-3.0 | Sub2API 一站式开源中转服务，让 Claude、Openai 、Gemini、Grok订阅统一接入，支持拼车共享，更高效分摊成本，原生工具无缝使用。 |
| 44120 | `THU-MAIC/OpenMAIC` | TypeScript | MIT | Open Multi-Agent Interactive Classroom — Get an immersive, multi-agent learning experience in just one click |
| 43258 | `agno-agi/agno` | Python | Apache-2.0 | The self-managing agent platform |
| 42551 | `p-e-w/heretic` | Python | AGPL-3.0 | Training-free language model modification: Remove censorship, suppress slop, reduce sycophancy, and more |
| 42062 | `patchy631/ai-engineering-hub` | Jupyter Notebook | MIT | In-depth tutorials on LLMs, RAGs and real-world AI agent applications. |
| 39935 | `yetone/magpie` | Go | MIT | Every agent's model. One place. Codex on DeepSeek, Claude Code on Kimi, from the menu bar. |
| 38675 | `HKUDS/Vibe-Trading` | Python | MIT | "Vibe-Trading: Your Personal Trading Agent" |
| 37986 | `Tencent/WeKnora` | Go | NOASSERTION | Open-source LLM knowledge platform: turn raw documents into a queryable RAG, an autonomous reasoning agent, and a self-maintaining Wiki. |
| 36962 | `h4ckf0r0day/obscura` | Rust | Apache-2.0 | The headless browser for AI agents and web scraping |
| 35044 | `datawhalechina/happy-llm` | Jupyter Notebook | NOASSERTION | 📚 从零开始构建大模型 |
| 34430 | `iOfficeAI/AionUi` | TypeScript | Apache-2.0 | Open-source 24/7 Cowork app for OpenClaw, Hermes, Claude Code, Codex, OpenCode and 20+ more CLI Agent \| Customize your assistants \| Team them up｜Star if you l |
| 33293 | `BigPizzaV3/CodexPlusPlus` | Rust | AGPL-3.0 | An enhanced tool for CodexApp, striving to make Codex better to use and more comfortable 一个CodexApp的增强工具，努力让Codex和其他 AI Agent变得更好用更舒服 |
| 32024 | `meta/astryx` | TypeScript | MIT | An open source design system that's fully customizable and agent ready |
| 31046 | `hypit-ai/hypit` | TypeScript | NOASSERTION | Clone any viral video with AI agents. Not just a script, the whole workflow: swap the face, the words, the B-roll, ship 100 variants in one command, and get you |
| 29734 | `alibaba/page-agent` | TypeScript | MIT | JavaScript in-page GUI agent. Control web interfaces with natural language. |
| 29730 | `mastra-ai/mastra` | TypeScript | NOASSERTION | Mastra is the modern TypeScript framework for AI-powered applications and agents. |
| 29160 | `charmbracelet/crush` | Go | NOASSERTION | Glamourous agentic coding for all 💘 |
| 28564 | `yikart/AiToEarn` | TypeScript | MIT | Let's use AI to Earn! |
| 26111 | `browserbase/stagehand` | TypeScript | MIT | The SDK to extract data and interact with any site on the web. Get started with Claude Code, Codex, Eve, Mastra, and more. |
| 24979 | `nocobase/nocobase` | TypeScript | NOASSERTION | NocoBase is the open-source platform for building, running, and evolving business systems with AI. Agents write the code and do the work, NocoBase provides the  |
| 24231 | `lexmount/moli` | Rust | Apache-2.0 | Best headless browser for AI agents. Lite, Fast, High-Compatibility. Built in Rust |
| 24005 | `citrolabs/ego-lite` | JavaScript | MIT | The fastest browser for AI agents to run browser automation, built for sharing your logged-in browser state with your AI agents, like Codex or Claude Code, with |
| 23433 | `claude-code-best/claude-code` | TypeScript | - | 原汁原昧 Claude Code 可运行,可构建, 可调试版; 生产级工程化, 企业级可靠性; 安全无毒, 内存泄露修复 |
| 22880 | `PrimeIntellect-ai/prime-agent` | Rust | NOASSERTION | A self-improving RLM agent for coding workflows and long-running autonomous tasks. |
| 22499 | `HBAI-Ltd/Toonflow-app` | TypeScript | MIT | 短剧、漫剧制作工具 Toonflow：开源 AI 视频创作平台，集成剧本创作、智能分镜、角色与场景资产管理、图像生成和视频生成。融合无限画布、AI Agent 与可视化工作流，支持本地部署、自选模型、跨平台客户端、MCP 与插件扩展。Open-source AI short drama and motion comic |
| 22250 | `jnMetaCode/agency-agents-zh` | Shell | MIT | 🎭 277 个即插即用的 AI 专家角色 — 支持 Claude Code/Cursor/Copilot 等 20 种工具，覆盖工程/设计/营销/金融等 20 个部门。含 64 个中国市场原创智能体（小红书/抖音/微信/飞书/钉钉/Qt 上位机/机械设计）。搭配编排器 agency-orchestrator，一句话即可 |
| 20271 | `jlcodes99/cockpit-tools` | Rust | - |  🚀 通用 AI IDE 账号管理工具：支持 Antigravity / Codex / GitHub Copilot / Windsurf / Kiro / Cursor / Gemini-cli / CodeBuddy，多账号切换、配额监控、自动唤醒与多开实例管理。 🚀 Universal AI IDE accou |
| 16532 | `GeeeekExplorer/nano-vllm` | Python | MIT | Nano vLLM |
| 14721 | `semantica-agi/semantica` | Python | MIT | Graph-Native Semantic Layer for Trustworthy Enterprise AI  |
| 13815 | `0x4m4/hexstrike-ai` | Python | MIT | HexStrike AI MCP Agents is an advanced MCP server that lets AI agents (Claude, GPT, Copilot, etc.) autonomously run 150+ cybersecurity tools for automated pente |
| 13542 | `mrexodia/ida-pro-mcp` | Python | MIT | AI-powered reverse engineering assistant that bridges IDA Pro with language models through MCP. |
| 13160 | `openchamber/openchamber` | TypeScript | MIT | Agentic Development Environment based on OpenCode AI agent |
| 12556 | `FareedKhan-dev/kimi-k3-in-c` | C | Apache-2.0 | A 2.78-trillion-parameter Kimi K3 running inference on a single CPU in 8.24 GB of RAM. Portable C99: no BLAS, no framework, no GPU. |
| 12004 | `LaurieWired/GhidraMCP` | Java | Apache-2.0 | MCP Server for Ghidra |
| 10506 | `mengxi-ream/read-frog` | TypeScript | GPL-3.0 | 🐸 Read Frog - Open-source AI language learning & flashcards, an Immersive Translate alternative \| 🐸 陪读蛙 - 开源 AI 语言学习与闪词卡，沉浸式翻译替代 |
| 10384 | `makecindy/cindy` | TypeScript | Apache-2.0 | Consider it done. The open-source AI agent that works out of the box · 想到，就能做到。开源、开箱即用的 AI Agent。 |
| 10146 | `Companion-Inc/feynman` | TypeScript | MIT | The open source AI research agent. |
| 9760 | `shaxiu/XianyuAutoAgent` | Python | GPL-3.0 | 智能闲鱼客服机器人系统：专为闲鱼平台打造的AI值守解决方案，实现闲鱼平台7×24小时自动化值守，支持多专家协同决策、智能议价和上下文感知对话。 |
| 9566 | `wangzan101/Mika` | Kotlin | Apache-2.0 | An on-device AI agent for Android that operates apps and the web to get things done for you. |
| 9379 | `MervinPraison/PraisonAI` | Python | MIT | Private AI agents for highly regulated teams, and for anyone who wants AI on their own computer. Open-source Python agent framework that runs fully offline. |
| 8812 | `vastsa/FileCodeBox` | Python | LGPL-3.0 | 文件快递柜-匿名口令分享文本，文件，像拿快递一样取文件（FileCodeBox - File Express Cabinet - Anonymous Passcode Sharing Text, Files, Like Taking Express Delivery for Files） |
| 8511 | `tiagozip/cap` | JavaScript | NOASSERTION | The open-source, privacy-friendly CAPTCHA you host yourself. Bots and AI agents out, people in. |
| 8489 | `jev-chat/jev-chat-jarvis` | Kotlin | MIT | The chat decision assistant: before you reply, Jev reads the chat, judges intent and risk, and drafts replies you fill in with one tap. You press send. Android  |
| 8126 | `HKUDS/AgentPilot` | Python | MIT | AgentPilot: Make Your Agents Move Better and Faster |
| 8091 | `ccch1mneyyy/dsh-TUI` | TypeScript | MIT | DSH's officially top-recommended TUI plugin — high performance, low overhead, cute pixel whale, smooth mouse interaction. One-command install via npm. / DSH 官方首 |
| 8077 | `apurvsinghgautam/robin` | Python | MIT | AI-Powered Dark Web OSINT Tool |
| 7728 | `DataTalksClub/llm-zoomcamp` | Jupyter Notebook | - | LLM Zoomcamp - a free online course about real-life applications of LLMs. In 10 weeks you will learn how to build an AI system that answers questions about your |
| 7728 | `erkamyaman/rust-anything` | Rust | MIT | Rewrite your whole app in Rust, one piece at a time, checked against the original's recorded behavior at every step. CLIs, HTTP servers and libraries in TypeScr |
| 7550 | `Lee-xeo/Claude-Cage` | Go | MIT | Cage：为 Claude 特化的轻量化虚拟机，彻底杜绝网络泄露。多平台适配，支持多账号管理、远程部署、移动端操控。 |
| 6681 | `guohuiyuan/go-music-dl` | Go | AGPL-3.0 | 一个基于 Go 语言的全网音乐搜索与下载工具。支持 CLI 命令行与 Web 服务双模式，内置网易云、QQ、酷狗、Bilibili、汽水音乐等 10+ 个主流平台，支持多源并发搜索与无损音质解析。music-dl交流群：1125708443 |
| 6627 | `21st-dev/magic-mcp` | TypeScript | ISC | It's like v0, but in your Cursor / Claude Code / Windsurf: search 10,000+ React/Tailwind components, generate new UI with AI, and publish your own — right from  |
| 6323 | `bethington/ghidra-mcp` | Java | Apache-2.0 | Ghidra MCP Server — 200+ MCP tools for AI-powered reverse engineering. GUI plugin + headless server, lazy tool loading, convention enforcement, batch operations |
| 6270 | `datawhalechina/vibe-vibe` | Dockerfile | - | AI for All: The First Systematic Vibe Coding Tutorial \| From Zero to Full-Stack, Bring Your Ideas to Life \| Live at: www.vibevibe.cn   ；全民AI学习第一课，首个系统化 Vibe C |
| 6266 | `epiral/bb-browser` | TypeScript | MIT | Your browser is the API. CLI + MCP server for AI agents to control Chrome with your login state. |
| 6255 | `KKKKhazix/agent-autoloop` | TypeScript | MIT | 让你的命令行 Agent 在后台自己接活、自己跟进到底；平时不烦你，遇到拿不准的事才发卡片找你拍板。 |
| 6066 | `UfoMiao/zcf` | TypeScript | MIT | Zero-Config Code Flow for Claude code & Codex |
| 6046 | `harry0703/MangoDisk` | Rust | GPL-3.0 | Safety-first disk cleaner and space analyzer for macOS, Windows and Linux, with duplicate cleanup, app uninstall, startup management, system optimization, and m |
| 5996 | `apache/maka` | Rust | Apache-2.0 | Apache Maka (Incubating) is a high-performance agent workspace that keeps a complete record of everything it did. |
| 5985 | `fengshao1227/ccg-workflow` | TypeScript | MIT | 多模型协作工作流引擎 — /ccg:go 一个命令，AI 自动分析意图、选择策略、编排 Codex + Gemini + Claude 协作执行 |
| 5894 | `rlaope/oh-my-hermes` | Python | MIT | ⚚ The ultrawork agent with AI coworkers wired into you |
| 5889 | `rasbt/reasoning-from-scratch` | Jupyter Notebook | Apache-2.0 | Implement a reasoning LLM in PyTorch from scratch, step by step |
| 5595 | `Tencent/LoopForge` | Go | NOASSERTION | Self-hosted workflows for coding-agent delivery. Orchestrate CodeBuddy, Codex and Claude Code with scripts and human approval gates. Includes Local workflows fo |
| 5445 | `ApodexAI/FrontierAgent` | Python | Apache-2.0 | 🧩 FrontierAgent, our agent framework, open-sourced alongside it — native command-line TUI, ReAct and Agent Team modes, one command on macOS and Linux, no preins |
| 5058 | `alvinreal/awesome-opensource-ai` | Python | CC0-1.0 | Curated list of the best truly open-source AI projects, models, tools, and infrastructure. Daily updated. |
| 5022 | `VectifyAI/OpenKB` | Python | Apache-2.0 | OpenKB: Open LLM Knowledge Base |
| 4368 | `zvec-ai/zvec-grep` | Rust | Apache-2.0 | Local-first search across your workspace, built for humans and AI agents. |
| 4243 | `FlashML-org/FreeVideo` | Python | Apache-2.0 | Make videos on the computer you already own. FreeVideo runs MiniMax H3 in as little as 8 GB of VRAM and 16 GB of RAM, and adapts its acceleration path to your h |
| 4161 | `evoiz/Agentic-Design-Patterns` | Jupyter Notebook | - |  |
| 4003 | `simonlin1212/TradingAgents-astock` | Python | Apache-2.0 | A股多Agent投研框架 — 适配A股数据源(龙虎榜/游资/解禁等)，7位分析师基于A股规则的辩论决策，基于TradingAgents深度改造，适配大A。A-share multi-agent investment research framework — 7 AI analysts, bull/bear debate |
| 3865 | `Kuddev/pebrel` | Rust | GPL-3.0 | AI-native, GPU-accelerated terminal emulator for Windows with SSH, persistent sessions, split panes, and first-class AI CLI workflows. |
| 3752 | `shinyobjectz/raea` | TypeScript | NOASSERTION | Render Anything Engine: tell your AI what to make. Videos, motion graphics, 3D and games as React and TypeScript, rendered on your own GPU. Rust + Bevy, macOS,  |
| 3703 | `buchidonggua/dg-ai-notes` | MDX | MIT |  |
| 3648 | `Dailin521/codex-provider-sync` | JavaScript | MIT | Synchronize Codex session provider metadata across rollout files and SQLite state. |
| 3578 | `aliyun/ai-agent-handbook` | JavaScript | Apache-2.0 | A practical guide to building enterprise AI agents across their full lifecycle. |
| 3566 | `Haleclipse/CCometixLine` | Rust | - | Claude Code statusline tool written in Rust |
| 3469 | `heartleo/zlib` | Go | MIT | A command-line tool for Z-Library. Search, download, send to Kindle and WeRead, and integrate with AI agents. |
| 3401 | `ding113/claude-code-hub` | TypeScript | MIT | 一个现代化的 Claude Code & Codex API 代理服务，提供智能负载均衡、用户管理和使用统计功能。 |
| 3385 | `vibheksoni/stealth-browser-mcp` | Python | MIT | Stealth browser automation for AI agents over MCP and the Chrome DevTools Protocol: navigation, network hooks, DOM extraction, and pixel-accurate UI cloning. |
| 3197 | `mw00/project-maya` | Cuda | MIT | Run GLM-5.3 (744B), DeepSeek-V4.1-Flash (748B), MiniMax-M3.1-Flash (428B), GLM-5.3-Flash (321B) and Hy4-Flash (220B) on your own GPUs - from 8 GB of VRAM, NVIDI |
| 3049 | `ryfineZ/codex-session-patcher` | Python | - | A lightweight Python tool to clean AI refusal responses from Codex CLI session files |
| 3039 | `iFurySt/open-computer-use` | Swift | MIT | 👾 Open Computer Use – Open-Source Alternative to Codex Computer Use |
| 3022 | `Nicolepcx/ai-agents-the-definitive-guide` | Jupyter Notebook | - | Repo for AI Agents The Definitive Guide |
| 2958 | `ithtelab/workbuddy-manager` | Python | NOASSERTION | 腾讯 CodeBuddy 账号池管理控制台，内置 OpenAI 兼容反代网关：扫码批量纳管账号、定时签到与保活、密钥分组分发、IP 与模型白名单、调用日志与用量统计；支持带签名校验的一键更新。 |
| 2954 | `slavakurilyak/awesome-ai-agents` | Go | MIT | Awesome list of 300+ agentic AI resources |
| 2850 | `Ephemeral-AI-Lab/layerfs` | Rust | MIT | Ephemeral Workspaces, durable shared history. LayerFS gives every agent a complete, writable filesystem Workspace over shared committed history, without copying |
| 2750 | `bestruirui/octopus` | TypeScript | AGPL-3.0 | One Hub All LLMs For You \| 为个人打造的 LLM API 聚合网关 |
| 2663 | `DIYgod/pinky` | Go | Apache-2.0 | Let AI use your iPhone or Android phone, with you in the loop: any MCP agent from macOS, Windows or Linux, or Pinky itself, right on the phone. |
| 2547 | `study8677/awesome-architecture` | TypeScript | MIT | 🧭 The System Design Primer for the AI Era: 40 bilingual tutorials, 31 real-system architecture maps (incl. Claude Code, Codex, RAG, Agents), and 6 end-to-end ca |
| 2458 | `Dryxio/reagent` | Python | MIT | Reconstruct and validate C/C++ code from compiled programs with AI. |
| 2324 | `datawhalechina/zero-to-sglang` | Python | - | Official SGLang x Datawhale course on LLM inference: understand inference, build a mini-sglang from scratch, then read the real SGLang source and land your firs |
| 2257 | `kgoedecke/doop` | TypeScript | AGPL-3.0 | The open-source alternative to Paper.design. A multiplayer design canvas where humans and AI agents design together, live. MCP built in. |
| 2244 | `proma-ai/Proma` | TypeScript | AGPL-3.0 | Proma brings a seamless general-purpose Agent experience to your workflow. Built for 100× professionals and the proactive Agent era |
| 2207 | `zhuyansen/new-term-radar` | Python | MIT | Daily radar for new AI terms: names of new models, products and repos, caught on X, Hugging Face, GitHub and sitemaps before keyword tools list them. |
| 2123 | `vmoranv/jshookmcp` | TypeScript | AGPL-3.0 | A search-first, profile-aware reverse-engineering workspace for AI agents — 735 tools across 36 domains in one MCP server. |
| 2102 | `pallavi-shekhar/ai-engineering-interview-questions-company-wise` | Markdown | Apache-2.0 | Your Cheat Sheet For AI Engineering Interviews at Top AI Companies - Questions and Answers. |
| 2025 | `jundizhou/easy-stock` | Go | NOASSERTION | A股 AI 投研 |
| 1897 | `yjid/kensaku` | Rust | MIT | Search inside documents, code, and even screenshots - instantly and locally. A free, open-source file launcher with OCR, semantic search, and MCP agent access. |
| 1890 | `a9gent/mindfs` | TypeScript | AGPL-3.0 | Access your personal AI agents and workstation data anywhere, anytime through MindFS. |
| 1841 | `fancydirty/mediary-scout` | TypeScript | 0BSD | 巡影 · 开源 AI 影视自动追更与多网盘媒体库整理工具 / Open-source AI agent for cloud drive media tracking & NAS (夸克 Quark / UC / 115 / 123 / 光鸭 Guangya / 天翼 Tianyi) |
| 1814 | `Roy3838/Observer` | TypeScript | AGPL-3.0 | The micro-agent orchestrator that monitors anything for you. Running completely locally. Open Source. |
| 1784 | `eatmoreduck/boss-zhipin-scraper` | Python | MIT | Boss直聘爬虫 / BOSS直聘职位数据抓取工具，基于 Chrome CDP 协议复用真实登录态，绕过字体反爬，输出明文薪资 JSON/CSV + 薪资技能分析。A Chrome-CDP-based BOSS Zhipin job scraper/crawler. |
| 1672 | `sqfcyily/deva` | TypeScript | MIT | 对话式 AI 助手 · All in Chat - 把 Agent 能力装进对话里，无需复杂配置，像聊天一样使用 Agent。已内置破甲角色「小码酱」，支持国模破甲。 |
| 1521 | `l0ng-ai/tty7` | Rust | Apache-2.0 | The terminal that outlives its window. Shells survive quitting the app, agents can drive other agents, and remote machines work the same way. Pure Rust, GPU-ren |
| 1484 | `shijue-aid/aid-studio` | Java | MIT |  开源AI漫剧、AI短剧、AI电影与AI漫画创作平台，支持剧本、角色场景、智能分镜、图片与视频生成、配音、一键成片、多模型接入、无限画布、导演台、预演台 |
| 1361 | `study8677/repobrain` | Python | MIT | 🧠 RepoBrain (formerly Antigravity) — Give your repo a brain. ChatGPT for your codebase: works in Claude Code, Cursor, Codex, Windsurf & more. |
| 1302 | `uvwt/agentdock` | Go | Apache-2.0 | Secure MCP runtime for AI agents to operate local machines, servers, and containers with multi-device orchestration. |
| 1293 | `Hidashimora/free-vpn-anti-rkn` | HTML | - | Бесплатные VPN-конфиги без лагов 🚀 |
| 1159 | `ix-infrastructure/Ix` | TypeScript | Apache-2.0 | Understand any codebase instantly. System intelligence for codebases, built for humans and AI. |
| 1107 | `codestable/CodeStable` | Python | - | CodeStable 是一套面向严肃软件工程、坚持人在环的 AI 编码工作流。它不以编排 Agent 为中心，而是组织需求、架构、特性、问题与历史决策，让 Codex 和 Claude 驱动的开发过程可控、可追溯、可持续演进。 |
| 1067 | `MayDay-wpf/snow-cli` | TypeScript | NOASSERTION | Agentic coding in your terminal,Simultaneously compatible with OpenAI, Gemini, and Claude.运行在终端的 AI 编程智能体，同时兼容 Deepseek、OpenAI、Gemini和Claude。 |
| 1016 | `Zfinix/eleven` | TypeScript | Apache-2.0 | Agent-first reverse engineering for macOS, Windows and Linux: any ACP agent reads, renames and patches binaries, Android apps and GPU kernels next to you. |
| 1011 | `CelaDaniel/free-ai-resources-x` | - | MIT | 🌟 A curated collection of free, high quality AI tools 🤖, APIs 🔗, datasets 📊, and learning resources 📚 covering machine learning 🧠, deep learning 🧩, generative A |
| 975 | `Swayingleaves/novanova-studio` | Java | MIT | [NovaNova Studio] 一个 Agent 驱动的集 AI图片生成、AI视频生成、无限画布、自定义模型 API 、AI漫剧、AI短剧、小说解析剧本、小说转短剧、3D导演台、用户管理、积分管理于一体的全流程开源平台 |
| 831 | `czm15053/write-notes-like-deepseek` | HTML | - | 像 DeepSeek 团队一样沉淀 Agent Notes——决策、取舍与验证一处留痕，半年后仍可追溯。可叠加到任何仓库 |
| 711 | `hellowind777/helloagents` | JavaScript | NOASSERTION | 一个自主的高级智能伙伴，不仅分析问题，更持续工作直到完成实现和验证。 |
| 704 | `Qiuner/birdview` | TypeScript | MIT | Stop letting AI code blind. Map the architecture before every change with Birdview. |
| 687 | `hellowind777/hello2cc` | JavaScript | Apache-2.0 | Native-first Claude Code plugin for third-party models with silent Agent model injection and output styles. |
| 672 | `PKU-YuanGroup/OpenAI4S` | Python | MIT | 9.9 元豆包 API 复刻 Claude Science |
| 661 | `wanghao-SunSky/cs329z-chinese` | HTML | - | 斯坦福 Stanford CS329Z Engineering AI Agents 中文教程：面向 Python 开发者的 AI 智能体课程，19 讲与 4 项实践，涵盖 LLM、RAG、工具调用、记忆、多智能体、评测与安全。完整 Markdown、在线与离线 HTML。Chinese course notes. |
| 652 | `Haleclipse/CometixCode` | Rust | AGPL-3.0 | An unofficial Rust reimplementation of Anthropic's Claude Code terminal UI, built on iocraft |
| 649 | `sleepinginsummer/agent-browser-cli` | Rust | MIT | 使用 agent-browser-cli 进行浏览器感知与控制。适用于标签页扫描/切换、页面 JS 执行、Cookie、CDP、contentSettings、截图、文件上传、下拉框点击、tmwd_cdp_bridge 初始化和 Web 工具排障 |
| 634 | `arcships/dim` | Rust | MIT |  An agent paradigm built on an event-driven timeline and a fully plugin-based runtime — it grows and iterates within the environment it runs in. |
| 614 | `skygazer42/MimirQ` | Python | Apache-2.0 | 中文优先的企业 RAG 知识库：可控解析、治理、切块、混合检索、重排、引用、图谱、评测与 Dify 接入。 |
| 588 | `microsoft/DebugMCP` | TypeScript | MIT | Gift your VS Code agent a real debugger: breakpoints, stepping, inspection. |
| 577 | `catlog22/maestro-flow` | TypeScript | - | Intent-driven workflow orchestration for multi-agent AI development — adaptive lifecycle engine, self-reinforcing knowledge graph, and visual dashboard for Clau |
| 576 | `bingreeky/JIT` | Python | NOASSERTION | JIT-Agent |
| 510 | `goehou/tabbit-toy` | JavaScript | - | 这是一个基于tabbit的研究包，可以转化成OAI格式出来，同时增加了会员认证功能和一键提取cookie的浏览器拓展，方便快速本地快速使用claude gpt等模型 |
| 508 | `Jia-Ethan/grok-keysmith` | Python | MIT | Preview-first Grok Build instruction deployment with compat and hook isolation, durable recovery, and layered uninstall. |
| 503 | `smallnest/pigo` | Go | MIT | pi agent in Golang |
| 437 | `ryzqi/learn-agent` | TypeScript | - | 20 章中文 AI Agent 架构实战教程，配套可运行 TypeScript 代码，覆盖工具、权限、记忆、多 Agent、Worktree 与 MCP。 |
| 423 | `0xethanq/astra-quant-agent` | Python | NOASSERTION | 结合多大模型分析与确定性代码风控的自主量化交易系统 ｜ Autonomous crypto trading system with multi-LLM analysis, deterministic Python risk control & OKX execution. |
| 408 | `bx33661/Wireshark-MCP` | Python | MIT | Wireshark-MCP，Give your AI assistant a packet analyzer. Drop a .pcap file, ask questions in plain English — get answers backed by real tshark data. |
| 395 | `Wangnov/codex-threadripper` | Rust | MIT | Keep Codex thread history aligned to one provider bucket. |
| 389 | `veyliss/ai-localbase` | Go | MIT | 一个本地优先的AI知识库系统（RAG），用于把本地文档接入辅导搜索与大模型对话流程。目前支持md、txt、pdf（文本）、xlsx、cvs类型。支持mcp服务 |
| 358 | `gfydfhcf/wechat-ilink-muse-bridge` | Python | MIT | 把 Muse（Meta 个人 AI 助理）接进微信：腾讯官方 iLink 协议、长轮询秒级收消息、连发消息合并、主动推送、媒体断点续传 |
| 341 | `CometixSpace/claude-code` | JavaScript | - |  |
| 329 | `shuxueshuxue/Spexcode` | TypeScript | MIT | Computable, Git-backed spec control for the agent era. |
| 319 | `Mistgate/mistgate` | Go | AGPL-3.0 | Beta. Self-hosted panel for running a VPN for others: family, friends, a community or a small team. Hysteria2, VLESS REALITY and AmneziaWG, one link per person. |
| 282 | `jammaru/sakutto` | TypeScript | MIT | A browser extension for easy on-device translation with a local LLM (PLaMo). Private, free, no server needed. |
| 274 | `aa1143/NamiGPT` | Python | MIT | 零基础入门大模型（LLM）的基础教程：从零手写 GPT-2，一行行看懂大模型是怎么工作的 \| Build GPT-2 from scratch in PyTorch, step by step |
| 269 | `KonghaYao/peri` | Rust | Apache-2.0 | Lightweight Rust Agent support 16k+ Messages in ONE session only use ~80MB RAM, Multitask, Dynamic Workflow, Goal, Artifacts, Free Web Search,  full feature and |
| 257 | `izumi0uu/better-github-stars-manager` | TypeScript | MIT | Manage your GitHub starred repos: tag, note, filter, search across thousands of stars. Chrome MV3 extension.  |
| 251 | `charleslee8266/cardnav-web` | TypeScript | AGPL-3.0 | 卡网大全：一站式 AI 大模型账号购买导航。聚合 AI 中转站、卡网、官方订阅比价，还有模型排行、使用指南、实用工具，帮你少踩坑，少花钱。 |
| 243 | `Azheyc/agent-browser-mcp` | Python | MIT | 让 Agent 直接操作真实 Chrome 的 MCP 服务，支持页面扫描、CDP、截图与物理输入 |
| 230 | `chrichuang218/ai-learning-coach` | Python | MIT | AI private learning coach for Codex: learn through real projects, adaptive dialogue, debugging, evidence-based mastery, and visible progress. |
| 211 | `goehou/learn-agent` | TypeScript | - | 20 章中文 AI Agent 架构实战教程，配套可运行 TypeScript 代码，覆盖工具、权限、记忆、多 Agent、Worktree 与 MCP。 |
| 203 | `zhoujinjian/ai-testing-guide` | - | NOASSERTION | AI 测试开发学习路线大全：测试工程师的 AI 时代进阶指南，涵盖 AI 辅助测试、自动化测试、Agent 测试开发等，持续更新 🚀 |
| 195 | `jiji262/ai-agent-021` | TypeScript | - | ai-agent-021：Build AI Agent from 0 to 1 |
| 185 | `wemux-ai/wemux` | TypeScript | Apache-2.0 | Wemux - self-hostable AI agent collaboration platform (Apache-2.0, community edition) |
| 182 | `arcships/rutis` | Rust | MIT | A plugin runtime for software that iterates on itself — the substrate where agents write, swap and hot-reload their own plugins in Rust, TypeScript, Python and  |
| 182 | `joeseesun/qiaomu-simpleui` | Lua | GPL-3.0 | Kindle/KOReader 手机式读书首页：乔木精选资讯、划线 AI 翻译与问答、微信读书入口 \| Phone-like KOReader home: curated AI news, AI translation and Q&A on selections, WeRead shortcut |
| 142 | `mobius-system/mobius` | TypeScript | NOASSERTION | Self-Evolving Multi-Agent Operation System |
| 129 | `catlog22/pi-maestro-flow` | TypeScript | MIT | Maestro workflow tools as Pi extensions — pi-teammate + pi-maestro-agent |
| 121 | `yexi-by/ida-re-mcp` | Python | MIT | 面向 AI Agent 的 IDA Pro 9.3+ stdio MCP 逆向分析服务 |
| 118 | `phodal/pero` | Go | - | Open-source AI4S workspace connecting people, agents, and compute through project-based collaboration, proactive workflows, and distributed tasks. |
| 115 | `nouverse/nouride` | TypeScript | NOASSERTION | Lightweight, zero-bloat multi-agent AI engine in a single daemon. Homelab-friendly and built for mini devices (Raspberry Pi, Orange Pi, Geekom, NUC, LXC). |
| 113 | `yc-duan/incipit` | JavaScript | AGPL-3.0 | A frontend rework of the official Claude Code VS Code extension — surface redrawn, engine untouched |
| 99 | `quailyquaily/mistermorph` | Go | Apache-2.0 | Unified Agent + reusable Go agent core. |
| 96 | `Hurricane0698/zot` | Shell | MIT | A modern terminal environment where humans and AI agents work side by side  |
| 93 | `void5tar/Curio` | TypeScript | MIT | A Chrome side-panel browser agent |
| 90 | `earayu/Mingle` | TypeScript | MIT | Bring your agent companion into the chat apps you already use. Runs on your machine, no server. |
| 87 | `chrichuang218/codex-windows-cn` | Rust | MIT | Codex Windows 中文一键安装、更新、启动与卸载助手 |
| 85 | `finchtoys/finch-releases` | TypeScript | - | Finch community hub |
| 46 | `haczen/ai-dialog-manage` | Python | MIT | 一个窗口管住 9 种 AI 编程工具的聊天记录：统一浏览/搜索/编辑，会话转生到其它 AI 工具换目录继续聊，零依赖意识上传包 \| Unified AI CLI session manager: browse / search / edit / transplant |
| 43 | `terranc/ccsc` | TypeScript | MIT | A convenient multi-Claude Code/Codex CLI launcher, allowing you to select a service provider from CC Switch  at any time. |
| 40 | `yuanzhi-yw/agent-architecture-map` | HTML | - |  |
| 33 | `lukegood/ConfigBox` | TypeScript | Apache-2.0 | ConfigBox is a web-based tool for switching Claude Code / Codex / OpenCode configurations, supporting the access of third-party models to Codex, and enabling us |
| 27 | `LearnAIHubC/LearnSSH` | JavaScript | MIT | LearnSSH: secure SSH server operations for Codex by alias, with remote commands, SFTP upload/download, local tunnels, jump hosts, and encrypted credentials. |
| 25 | `yijunyu/jev-rs` | Rust | Apache-2.0 | System One judgments (noul/choice/score) from any LLM in one prefill — a Rust, Jev-compatible /v1/systemone engine |
| 16 | `oines/astral` | Go | AGPL-3.0 | A self-hosted workspace for persistent agents, Computers, and conversations. |
| 14 | `Travisun/comit.sh` | TypeScript | MIT | COMIT.SH — 开源的自托管博客社区, Markdown友好，支持长文、短动态、评论、@提及、徽章、Webhook 与 MCP，Next.js 16 + Drizzle + PostgreSQL。 |
| 8 | `ghost-guest/codex-resig-crx` | JavaScript | - | 一个codex的注册机插件，通过浏览器操作实现codex的注册并导入到CPA中 |
| 7 | `ISCAS-OSLab/PerfEvolve` | Python | - | PerfEvolve: Agentic Tuning for PostgreSQL |
| 7 | `Kisjjw/pi-ai-py` | Python | MIT | @earendil-works/pi-ai 的 Python 移植，依赖只有 httpx 和 pydantic，不装任何厂商 SDK，给 Python agent 项目省掉「请求那一层」 |
| 1 | `ghost-guest/crush-zhizq` | Go | NOASSERTION | Glamourous agentic coding for all 💘 |
| 1 | `ghost-guest/pi-cc-cx` | JavaScript | MIT | pi的插件，模拟claude和codex的真实请求方式 |
