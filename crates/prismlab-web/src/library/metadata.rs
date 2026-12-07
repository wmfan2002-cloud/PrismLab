//! PrismLab routing descriptions for the bundled, unmodified Skill sources.
//! Hints describe a method's actual scope; they do not grant its tools or setup.

use prismlab_collaboration::LibraryMetadata;
use prismlab_host::builtin_resources::BuiltinSkill;

fn values(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).into()).collect()
}

fn hints(task_types: &[&str], triggers: &[&str], deliverables: &[&str]) -> LibraryMetadata {
    LibraryMetadata {
        task_types: values(task_types),
        triggers: values(triggers),
        deliverables: values(deliverables),
        ..Default::default()
    }
}

fn grouped(
    group: &str,
    task_types: &[&str],
    triggers: &[&str],
    deliverables: &[&str],
) -> LibraryMetadata {
    LibraryMetadata {
        method_group: Some(group.into()),
        ..hints(task_types, triggers, deliverables)
    }
}

pub(super) fn builtin(skill: &BuiltinSkill) -> LibraryMetadata {
    let mut metadata = match (skill.pack.as_str(), skill.folder.as_str()) {
        ("ccfa", "ccf-common" | "ccf-humanization") => {
            let mut metadata = hints(
                &["科研协作前置规则"],
                &[&skill.name],
                &["适用的证据与交接约定"],
            );
            // Added through a specialist's declared dependencies, not broad prose.
            metadata.automatic = false;
            metadata
        }
        ("ccfa", "ccf-experiment-designer")
        | ("research-writing", "experiment-results-planning") => grouped(
            "experiment-design",
            &["实验设计", "结果分析"],
            &[
                "实验设计",
                "设计实验",
                "实验方案",
                "消融实验",
                "实验结果分析",
                "experiment design",
                "ablation",
                "evaluation plan",
            ],
            &["实验计划", "基线与指标", "消融矩阵", "结果解释"],
        ),
        ("ccfa", "ccf-literature-searcher") | ("research-writing", "literature-review") => grouped(
            "literature-search",
            &["文献检索", "文献综述"],
            &[
                "文献检索",
                "相关工作",
                "文献综述",
                "找论文",
                "检索论文",
                "literature search",
                "literature review",
                "related work",
            ],
            &["可核实论文清单", "研究空白", "相关工作综述"],
        ),
        ("ccfa", "ccf-literature-monitor") => hints(
            &["新论文跟踪"],
            &[
                "论文跟踪",
                "新论文",
                "竞品监控",
                "literature monitor",
                "latest papers",
            ],
            &["带日期的论文更新", "与现有工作的重叠分析"],
        ),
        ("ccfa", "ccf-idea-optimizer") | ("research-writing", "brainstorming-research") => grouped(
            "research-idea",
            &["研究选题", "研究机制设计"],
            &[
                "研究想法",
                "研究选题",
                "优化 idea",
                "优化idea",
                "research idea",
                "research question",
                "研究方向探索",
            ],
            &["研究问题", "机制假设", "证据计划"],
        ),
        ("ccfa", "ccf-idea-reviewer") => hints(
            &["研究想法评估"],
            &[
                "评估想法",
                "想法评估",
                "创新性",
                "值不值得做",
                "idea review",
                "evaluate research idea",
            ],
            &["价值与新颖性判断", "关键反证", "方向建议"],
        ),
        ("ccfa", "ccf-integrity-auditor") | ("open-science", "traceability-review") => grouped(
            "integrity-audit",
            &["论断审计", "证据追溯"],
            &[
                "论断审计",
                "引用核验",
                "数字一致性",
                "可追溯性",
                "证据追溯",
                "citation audit",
                "claim audit",
                "traceability",
            ],
            &["论断与来源对照", "数字核查结果", "证据缺口"],
        ),
        ("ccfa", "ccf-paper-reviewer")
        | ("paper-review", "paper-review")
        | ("research-writing", "peer-review") => grouped(
            "paper-review",
            &["论文评审", "投稿前自审"],
            &[
                "论文评审",
                "审稿意见",
                "审稿",
                "稿件审核",
                "投稿前自审",
                "paper review",
                "manuscript review",
                "peer review",
            ],
            &["有依据的评审意见", "贡献与实验评估", "修改优先级"],
        ),
        ("ccfa", "ccf-paper-writer") | ("paper-writing", "research-paper-writing") => grouped(
            "paper-writing",
            &["论文写作", "论文修改"],
            &[
                "论文写作",
                "撰写论文",
                "修改论文",
                "论文润色",
                "写摘要",
                "写引言",
                "paper writing",
                "write a paper",
                "revise manuscript",
                "abstract writing",
            ],
            &["论文初稿", "章节修订", "论断与证据一致的正文"],
        ),
        ("ccfa", "ccf-paper-to-exemplar") => hints(
            &["写作范例提炼"],
            &["写作范例", "范例卡片", "paper exemplar", "writing exemplar"],
            &["带出处的范例卡片", "论证结构与语言惯例"],
        ),
        ("ccfa", "ccf-pipeline-orchestrator") => hints(
            &["科研项目规划"],
            &[
                "科研流程规划",
                "科研项目规划",
                "端到端科研",
                "research pipeline",
                "research orchestration",
            ],
            &["研究分工", "阶段交付与依赖", "研究进展计划"],
        ),
        ("ccfa", "ccf-project-scaffolder") => hints(
            &["科研项目初始化"],
            &[
                "科研项目初始化",
                "科研目录搭建",
                "论文模板准备",
                "research project setup",
            ],
            &["科研目录", "LaTeX 模板", "产物约定"],
        ),
        ("ccfa", "ccf-rebuttal-writer") => grouped(
            "rebuttal",
            &["回复审稿", "重投规划"],
            &[
                "rebuttal",
                "回复审稿",
                "审稿回复",
                "作者回复",
                "返修",
                "审稿人意见",
                "response to reviewers",
                "major revision",
                "minor revision",
                "point-by-point",
                "重投计划",
            ],
            &["逐条回复", "修订清单", "重投计划"],
        ),
        ("ccfa", "ccf-research-engineer") => hints(
            &["论文复现", "科研实现"],
            &[
                "论文复现",
                "复现基线",
                "科研代码",
                "模型实现",
                "训练调试",
                "paper reproduction",
                "reproduce baseline",
            ],
            &["模型实现", "复现记录", "测量与性能改进"],
        ),
        ("ccfa", "ccf-skill-forger") | ("pocock-skills", "writing-for-agents") => grouped(
            "agent-docs",
            &["Skill 维护", "Agent 文档"],
            &[
                "skill 维护",
                "维护技能",
                "编写 skill",
                "创建技能",
                "agents.md",
                "claude.md",
                "skill.md",
                "writing for agents",
            ],
            &["明确触发条件的技能", "Agent 工作约定", "可执行文档"],
        ),
        ("ccfa", "ccf-submission-checker") => hints(
            &["投稿检查"],
            &[
                "投稿检查",
                "投稿包",
                "匿名检查",
                "页数限制",
                "submission check",
                "camera ready",
            ],
            &["投稿检查清单", "格式与匿名问题", "可提交文件"],
        ),
        ("ccfa", "ccf-visual-composer") => grouped(
            "plotting",
            &["科研绘图", "图表美化"],
            &[
                "科研绘图",
                "实验结果图",
                "论文图表",
                "消融可视化",
                "图表美化",
                "publication figure",
                "scientific figure",
                "plot results",
            ],
            &["可发表图表", "多面板图", "可编辑图形"],
        ),
        ("open-science", "publication-figures") | ("research-writing", "figures-python") => {
            grouped(
                "plotting",
                &["科研绘图", "图表美化"],
                &[
                    "科研绘图",
                    "实验结果图",
                    "论文图表",
                    "消融可视化",
                    "图表美化",
                    "matplotlib",
                    "seaborn",
                    "画图",
                    "绘图",
                    "publication figure",
                    "scientific figure",
                    "plot results",
                ],
                &["可发表图表", "多面板图", "可编辑图形"],
            )
        }
        ("figure-prompt", "academic-figure-prompt") => grouped(
            "figure-prompt",
            &["配图提示词"],
            &[
                "配图提示词",
                "生图提示词",
                "框架图提示词",
                "架构图提示词",
                "figure prompt",
                "image prompt",
                "diagram prompt",
            ],
            &["完整生图提示词", "结构与视觉描述"],
        ),
        ("figure-prompt", "academic-figure-prompt-pastel") => grouped(
            "figure-prompt",
            &["清新风格配图提示词"],
            &[
                "清新风格配图",
                "清新配图",
                "浅色风格配图",
                "清新风格提示词",
                "pastel figure",
                "pastel prompt",
                "pastel diagram",
                "iclr 风格配图",
                "neurips 风格配图",
            ],
            &["清新浅色风格生图提示词", "结构与配色描述"],
        ),
        ("research-writing", "figures-diagram") => grouped(
            "figure-prompt",
            &["配图提示词"],
            &[
                "配图提示词",
                "流程图提示词",
                "架构图提示词",
                "概念图提示词",
                "diagram prompt",
            ],
            &["完整生图提示词", "结构与视觉描述"],
        ),
        ("anti-defensive", "anti-defensive-writing") => {
            let mut metadata = grouped(
                "anti-defensive",
                &["学术表达改进"],
                &[
                    "防御性写作",
                    "去套话",
                    "机器腔",
                    "论文润色",
                    "anti-defensive",
                    "academic prose",
                ],
                &["直接清晰的学术正文"],
            );
            metadata.language = Some("zh".into());
            metadata
        }
        ("anti-defensive", "anti-defensive-writing-en") => {
            let mut metadata = grouped(
                "anti-defensive",
                &["学术表达改进"],
                &[
                    "防御性写作",
                    "去套话",
                    "机器腔",
                    "论文润色",
                    "anti-defensive",
                    "academic prose",
                ],
                &["直接清晰的英文学术正文"],
            );
            metadata.language = Some("en".into());
            metadata
        }
        ("paper-skills", "composer") | ("research-writing", "writing-humanities") => grouped(
            "humanities-writing",
            &["人文社科论文写作"],
            &[
                "哲学论文",
                "人文论文",
                "社会科学论文",
                "humanities paper",
                "philosophy paper",
            ],
            &["章节正文", "跨章节论证"],
        ),
        ("paper-skills", "strategist") => hints(
            &["人文论文规划"],
            &[
                "哲学选题",
                "人文选题",
                "跨学科选题",
                "philosophy research",
                "humanities outline",
            ],
            &["原创性评估", "论文提纲"],
        ),
        ("research-writing", "evidence-driven-writing")
        | ("hermes-research", "grounded-citations") => grouped(
            "citation-evidence",
            &["引用与证据写作"],
            &[
                "相关工作",
                "文献综述",
                "引用核验",
                "引文核对",
                "grounded citations",
                "evidence-driven writing",
                "related work",
            ],
            &["来源支持的论断", "可追溯引用"],
        ),
        ("research-writing", "environment-setup") => {
            let mut metadata = hints(
                &["绘图环境配置"],
                &[
                    "安装 conda",
                    "安装conda",
                    "安装 miniconda",
                    "绘图环境",
                    "conda setup",
                    "miniconda install",
                ],
                &["可用的 Python 绘图环境"],
            );
            // Environment installation should be selected explicitly, not auto-injected.
            metadata.automatic = false;
            metadata
        }
        ("research-writing", "latex-output") => hints(
            &["LaTeX 排版"],
            &["latex", "tex 模板", "论文排版"],
            &["LaTeX 正文", "模板适配"],
        ),
        ("research-writing", "paper-orchestration" | "using-research-writing") => grouped(
            "paper-orchestration",
            &["整篇论文统筹"],
            &["整篇论文", "论文全稿", "full manuscript", "whole paper"],
            &["写作计划", "章节依赖与整合"],
        ),
        ("research-writing", "prompts-collection") => hints(
            &["学术翻译与润色"],
            &[
                "学术翻译",
                "学术润色",
                "academic translation",
                "academic polishing",
            ],
            &["翻译与润色提示词"],
        ),
        ("research-writing", "statistical-analysis") | ("open-science", "stats-integrity") => {
            grouped(
                "statistical-analysis",
                &["统计分析"],
                &[
                    "统计分析",
                    "假设检验",
                    "稳健性检验",
                    "回归分析",
                    "显著性",
                    "置信区间",
                    "效应量",
                    "stata",
                    "spss",
                    "anova",
                    "t-test",
                    "p-value",
                    "meta-analysis",
                    "scipy",
                    "statsmodels",
                    "statistical analysis",
                    "hypothesis test",
                ],
                &["统计方法选择", "效应量与检验结果", "结果报告"],
            )
        }
        ("research-writing", "verification") => hints(
            &["论文完整性核查"],
            &[
                "论文完成核验",
                "章节完整性",
                "参考文献核对",
                "manuscript verification",
            ],
            &["核验记录", "剩余缺口"],
        ),
        ("research-writing", "writing-chapters" | "writing-core") => grouped(
            "chinese-paper-writing",
            &["中文论文撰写"],
            &[
                "中文论文",
                "中文期刊",
                "逐章撰写",
                "分章撰写",
                "chinese manuscript",
            ],
            &["中文论文正文", "章节修订"],
        ),
        ("research-writing", "writing-law") => hints(
            &["法学论文写作"],
            &["法学论文", "法律论文", "law paper", "legal scholarship"],
            &["法学论文正文", "引注"],
        ),
        ("research-writing", "writing-medical") => hints(
            &["医学论文写作"],
            &[
                "医学论文",
                "临床论文",
                "生物论文",
                "medical paper",
                "clinical manuscript",
            ],
            &["IMRaD 正文", "报告规范核对"],
        ),
        ("hermes-dev", "systematic-debugging") | ("pocock-skills", "diagnosing-bugs") => grouped(
            "debugging",
            &["缺陷诊断", "根因定位"],
            &[
                "调试",
                "排查",
                "根因",
                "bug",
                "debug",
                "debugging",
                "crash",
                "报错",
                "测试失败",
            ],
            &["可复现问题", "根因证据", "有依据的修复"],
        ),
        ("hermes-dev", "requesting-code-review") => hints(
            &["代码审查"],
            &[
                "代码审查",
                "代码评审",
                "code review",
                "review changes",
                "提交前检查",
            ],
            &["有位置的审查发现", "必要修复"],
        ),
        ("hermes-dev", "test-driven-development") | ("pocock-skills", "tdd") => grouped(
            "tdd",
            &["测试驱动开发"],
            &[
                "测试驱动",
                "tdd",
                "test driven",
                "test-driven",
                "红绿重构",
                "红-绿",
            ],
            &["可执行行为测试", "垂直切片实现"],
        ),
        ("hermes-dev", "simplify-code") => hints(
            &["代码精简"],
            &[
                "代码精简",
                "简化代码",
                "清理代码",
                "simplify code",
                "code cleanup",
            ],
            &["可维护的简化实现"],
        ),
        ("hermes-dev", "codebase-inspection") => hints(
            &["代码规模统计"],
            &[
                "代码行数",
                "语言构成",
                "注释比例",
                "pygount",
                "lines of code",
            ],
            &["代码规模与语言分布"],
        ),
        ("hermes-dev", "github") => {
            let mut metadata = hints(
                &["GitHub 协作"],
                &[
                    "pull request",
                    "gh cli",
                    "创建 pr",
                    "github issue",
                    "github 评审",
                    "github 登录",
                ],
                &["Pull Request", "Issue", "评审与仓库操作"],
            );
            // Depends on external `gh` CLI and user GitHub authentication.
            metadata.automatic = false;
            metadata
        }
        ("hermes-dev", "ast-grep") => {
            let mut metadata = hints(
                &["结构化代码迁移"],
                &[
                    "ast-grep",
                    "语法树搜索",
                    "结构化搜索",
                    "api 迁移",
                    "批量改写代码",
                ],
                &["代码模式查询", "迁移补丁"],
            );
            // Depends on external `ast-grep` / `sg` CLI installation.
            metadata.automatic = false;
            metadata
        }
        ("hermes-dev", "pr-lens") => hints(
            &["代码变更可视化"],
            &[
                "代码改动可视化",
                "变更可视化",
                "pr-lens",
                "visualize code changes",
            ],
            &["变更架构图", "数据流 SVG"],
        ),
        ("hermes-dev", "grill-me") => hints(
            &["设计方案质询"],
            &["方案质询", "质询方案", "grill me", "challenge assumptions"],
            &["设计假设核对", "取舍与边界"],
        ),
        ("hermes-dev", "docker-management") => {
            let mut metadata = hints(
                &["容器管理"],
                &["docker", "docker compose", "容器日志"],
                &["容器配置", "运行与排障记录"],
            );
            // Depends on local Docker daemon and CLI.
            metadata.automatic = false;
            metadata
        }
        ("hermes-dev", "architecture-diagram") => hints(
            &["系统架构图"],
            &[
                "系统架构图",
                "云架构图",
                "基础设施图",
                "architecture diagram",
            ],
            &["HTML/SVG 架构图"],
        ),
        ("hermes-research", "arxiv") => hints(
            &["arXiv 文献检索"],
            &["arxiv", "预印本检索"],
            &["论文摘要与全文链接"],
        ),
        ("hermes-research", "llm-wiki") => hints(
            &["研究知识库"],
            &["知识库笔记", "markdown 知识库", "llm wiki", "karpathy wiki"],
            &["相互链接的 Markdown 笔记"],
        ),
        ("hermes-research", "drug-discovery") => hints(
            &["药物发现"],
            &[
                "药物发现",
                "chembl",
                "类药性",
                "drug discovery",
                "drug-likeness",
            ],
            &["化合物检索", "药理研究资料"],
        ),
        ("open-science", "domain-check") => hints(
            &["科学分析代码审计"],
            &[
                "科学正确性",
                "分析代码审计",
                "数据泄漏检查",
                "scientific correctness",
                "domain check",
            ],
            &["单位与假设检查", "分析错误"],
        ),
        ("open-science", "large-file") => hints(
            &["大数据读取"],
            &[
                "大数据文件",
                "大文件读取",
                "csv",
                "tsv",
                "大csv",
                "表格数据",
                "parquet",
                "hdf5",
                "netcdf",
                "large data file",
            ],
            &["结构探查", "抽样与分块读取"],
        ),
        ("open-science", "remote-compute") => {
            let mut metadata = hints(
                &["远程计算"],
                &["ssh", "slurm", "远程服务器"],
                &["远程作业与结果"],
            );
            // The source requires OpenScience's SSH config and ssh_connect tool.
            metadata.automatic = false;
            metadata
        }
        ("open-science", "modal-run") => {
            let mut metadata = hints(&["Modal 计算"], &["modal"], &["Modal 函数与结果"]);
            // Its source assumes the OpenScience cloud-compute settings panel.
            metadata.automatic = false;
            metadata
        }
        ("rovai", "analyze-agent-codebase") => hints(
            &["Agent 架构分析"],
            &[
                "agent 架构",
                "agent源码",
                "agent 源码",
                "agent architecture",
                "agent codebase",
                "智能体源码",
            ],
            &["源码证据链", "架构与机制分析"],
        ),
        ("hermes-ml", _) => ml_hints(skill),
        _ => {
            // New bundled sources need a reviewed scope before automatic use.
            let mut metadata = hints(&[&skill.category], &[&skill.name], &[&skill.title]);
            metadata.automatic = false;
            metadata
        }
    };
    match (skill.pack.as_str(), skill.folder.as_str()) {
        ("ccfa", "ccf-humanization") => {}
        ("ccfa", "ccf-common") => {
            metadata.dependencies = values(&["builtin-ccfa-ccf-humanization"])
        }
        ("ccfa", _) => {
            metadata.dependencies =
                values(&["builtin-ccfa-ccf-humanization", "builtin-ccfa-ccf-common"])
        }
        _ => {}
    }
    if matches!(skill.folder.as_str(), "test-driven-development" | "tdd") {
        metadata.exclusions = values(&[
            "不做测试",
            "不写测试",
            "不运行测试",
            "无需测试",
            "不要测试",
            "跳过测试",
            "no tests",
            "skip tests",
            "without tests",
            "do not test",
        ]);
    } else if matches!(
        skill.folder.as_str(),
        "systematic-debugging" | "diagnosing-bugs"
    ) {
        metadata.exclusions = values(&[
            "仅修改文档",
            "只改文档",
            "更新文档",
            "修改 readme",
            "更新 readme",
            "docs only",
            "documentation only",
            "update readme",
            "readme only",
            "typo only",
            "拼写错误",
            "不排查",
        ]);
    } else if matches!(
        (skill.pack.as_str(), skill.folder.as_str()),
        ("ccfa", "ccf-paper-reviewer")
            | ("paper-review", "paper-review")
            | ("research-writing", "peer-review")
    ) {
        metadata.exclusions = values(&[
            "回复审稿",
            "审稿回复",
            "rebuttal",
            "response to reviewers",
            "代码审查",
            "code review",
        ]);
    } else if skill.folder == "requesting-code-review" {
        metadata.exclusions = values(&[
            "无需审查",
            "跳过审查",
            "不要代码审查",
            "no code review",
            "skip code review",
        ]);
    } else if matches!(
        (skill.pack.as_str(), skill.folder.as_str()),
        ("ccfa", "ccf-paper-writer") | ("paper-writing", "research-paper-writing")
    ) {
        metadata.exclusions = values(&["代码文档", "api 文档", "readme", "不写论文"]);
    } else if skill.pack == "anti-defensive" {
        metadata.exclusions =
            values(&["只改代码", "不改文字", "code only", "do not rewrite prose"]);
    } else if skill.pack == "rovai" {
        metadata.exclusions = values(&[
            "普通代码审查",
            "只修复",
            "直接实现",
            "ordinary code review",
            "implementation only",
        ]);
    } else if skill.folder == "environment-setup" {
        metadata.exclusions = values(&[
            "无需安装",
            "不要安装",
            "禁止安装",
            "no installation",
            "do not install",
        ]);
    } else if skill.pack == "figure-prompt" || skill.folder == "figures-diagram" {
        metadata.exclusions = values(&["不要提示词", "直接绘制", "no image prompt"]);
    }
    metadata
}

fn ml_hints(skill: &BuiltinSkill) -> LibraryMetadata {
    let (triggers, task_types, deliverables): (&[&str], &[&str], &[&str]) =
        match skill.folder.as_str() {
            "accelerate" => (
                &[
                    "hugging face accelerate",
                    "accelerate 多卡",
                    "accelerate 训练",
                ],
                &["分布式训练"],
                &["Accelerate 训练配置"],
            ),
            "chroma" => (&["chroma", "chromadb"], &["向量检索"], &["Chroma 检索实现"]),
            "evaluating-llms-harness" => (
                &[
                    "lm-evaluation-harness",
                    "lm eval",
                    "mmlu",
                    "gsm8k",
                    "大模型评测",
                ],
                &["模型评测"],
                &["评测配置与结果"],
            ),
            "faiss" => (&["faiss"], &["向量检索"], &["FAISS 索引"]),
            "flash-attention" => (
                &["flash attention", "flash-attention", "flashattention"],
                &["注意力性能优化"],
                &["注意力实现与测量"],
            ),
            "llama-cpp" => (
                &["llama.cpp", "llama-cpp", "gguf"],
                &["本地模型推理"],
                &["本地推理配置"],
            ),
            "serving-llms-vllm" => (&["vllm"], &["模型服务"], &["vLLM 服务与调优"]),
            "lambda-labs" => (
                &["lambda labs", "lambda gpu"],
                &["云计算配置"],
                &["Lambda GPU 作业"],
            ),
            "modal" => (
                &[
                    "modal gpu",
                    "modal cli",
                    "modal cloud",
                    "modal.com",
                    "modal 云",
                    "modal 平台",
                    "在 modal 上",
                    "on modal",
                ],
                &["云计算配置"],
                &["Modal 应用"],
            ),
            "segment-anything-model" => (
                &["segment anything", "segment-anything", "sam 分割"],
                &["图像分割"],
                &["分割掩码"],
            ),
            "nemo-curator" => (
                &["nemo curator", "nemo-curator"],
                &["训练数据处理"],
                &["数据清洗流程"],
            ),
            "peft" => (
                &["peft", "lora", "qlora"],
                &["参数高效微调"],
                &["微调配置与适配器"],
            ),
            "pytorch-fsdp" => (
                &["fsdp", "全分片数据并行"],
                &["分布式训练"],
                &["FSDP 训练配置"],
            ),
            "pytorch-lightning" => (
                &["pytorch lightning", "lightning trainer"],
                &["训练工程"],
                &["Lightning 训练循环"],
            ),
            "dspy" => (&["dspy"], &["提示优化"], &["声明式模型程序"]),
            "saelens" => (
                &["saelens", "稀疏自编码器"],
                &["可解释性研究"],
                &["特征分析与稀疏编码器"],
            ),
            "simpo" => (&["simpo"], &["偏好对齐"], &["SimPO 训练配置"]),
            "slime" => (&["slime"], &["强化学习后训练"], &["slime 训练配置"]),
            "tensorrt-llm" => (
                &["tensorrt-llm", "tensorrt llm"],
                &["模型推理优化"],
                &["TensorRT-LLM 推理引擎"],
            ),
            "torchtitan" => (
                &["torchtitan"],
                &["大规模预训练"],
                &["TorchTitan 分布式配置"],
            ),
            "axolotl" => (&["axolotl"], &["模型微调"], &["Axolotl YAML 配置"]),
            "unsloth" => (&["unsloth"], &["模型微调"], &["微调与导出配置"]),
            "jupyter-notebook" => (
                &["hamelnb", "jupyter live kernel"],
                &["交互数据分析"],
                &["持续内核分析记录"],
            ),
            _ => (&[], &[], &[]),
        };
    let mut metadata = hints(task_types, triggers, deliverables);
    // Live-kernel setup and cloud GPU account skills require explicit selection.
    if matches!(
        skill.folder.as_str(),
        "jupyter-notebook" | "lambda-labs" | "modal"
    ) || triggers.is_empty()
    {
        metadata.automatic = false;
    }
    metadata
}
