// 国际化（i18n）模块
// 支持中文/英文切换，所有前端中文字符串统一管理

const translations = {
  cn: {
    view: {
      favorites: "收藏",
      history: "历史",
      all: "全部",
    },
    action: {
      favorite: "收藏",
      unfavorite: "取消收藏",
      edit: "详情/编辑",
      delete: "删除",
      pasteAsPlainText: "粘贴为纯文本",
      showAll: "显示全部",
      viewFavorites: "查看收藏",
    },
    empty: {
      noFavorites: "暂无收藏内容",
      noFavoritesHint: "点击卡片上的爱心图标收藏内容",
      noHistory: "暂无剪贴板内容",
      noHistoryHint: "复制内容后将显示在这里",
      noFavoritesMatch: "未找到匹配的收藏内容",
      noHistoryMatch: "没有找到匹配的内容",
      // 空状态组件未显式传入文案时使用
      defaultText: "暂无剪贴板内容",
      defaultHint: "复制内容后将显示在这里",
    },
    toast: {
      addedToFavorites: "已添加到收藏",
      removedFromFavorites: "已取消收藏",
    },
    // 主窗口工具栏（按钮 title / aria-label、搜索框 placeholder 等）
    toolbar: {
      pageTitle: "SnipJet - 剪贴板监控",
      viewFavorites: "查看收藏",
      showAll: "显示全部",
      expander: "文本扩展",
      search: "搜索",
      searchPlaceholder: "搜索...",
      searchHistoryAriaLabel: "搜索剪贴板历史",
      closeSearch: "关闭搜索",
      pin: "固定",
      pinWindowAriaLabel: "固定窗口",
      settings: "设置",
      close: "关闭",
      closeWindowAriaLabel: "关闭窗口",
      backToTop: "回到顶部",
    },
    // 状态栏文案
    status: {
      initComplete: "初始化完成",
      initializing: "初始化中...",
      loading: "加载中...",
      mockNoTauri: "使用模拟数据（Tauri未连接）",
      mockLoadFailed: "使用模拟数据（加载失败）",
    },
    // 剪贴板条目相关
    item: {
      // {n} 为字数
      charCount: "{n}字",
      unknownSize: "未知尺寸",
      imageAlt: "剪贴板图片",
      imageLoadFailed: "[图片加载失败]",
      // Tauri 未连接时的模拟条目内容
      mockContent: "暂时没有剪贴板内容...",
    },
    // 剪贴板条目右下角的格式标签
    // text / html / markdown / rtf 是格式简写，两种语言下取同一份值；
    // image / files / custom 是普通文案，按语言翻译
    format: {
      text: "TEXT",
      plain: "TEXT",
      html: "HTML",
      markdown: "MD",
      rtf: "RTF",
      image: "图片",
      files: "文件",
      custom: "自定义",
    },
    // 窗口标题与窗口操作提示
    window: {
      detailTitle: "查看详情",
      openFailed: "无法打开新窗口",
      settingsTitle: "SnipJet 设置",
      expanderTitle: "SnipJet 文本扩展",
    },
    // 主窗口发往查看器窗口的导航提示
    navigation: {
      notFound: "未找到该剪贴板项的完整内容",
      noMoreItems: "没有更多项目可以导航",
      failed: "导航失败，请重试",
    },
    reader: {
      pageTitle: "SnipJet - 内容查看器",
      view: {
        render: "预览",
        text: "纯文本",
        source: "源码",
      },
      close: {
        title: "关闭",
        ariaLabel: "关闭窗口",
      },
      nav: {
        prev: "上一个",
        next: "下一个",
      },
      favorite: {
        add: "添加到收藏",
        remove: "取消收藏",
      },
      // {n} 为字数
      charCount: {
        selected: "已选 {n} 字",
        total: "共 {n} 字",
      },
      unknown: "未知",
      image: {
        alt: "剪贴板图片",
        // {w} 宽，{h} 高
        dimensions: "尺寸: {w} × {h}",
        // {s} 为已格式化的大小文本
        size: "大小: {s}",
        // {error} 为错误信息
        loadFailed: "[图片加载失败: {error}]",
      },
      contentUnavailable: "无法读取内容或内容已过期。",
      saved: "已保存!",
      copied: "已复制!",
      // {error} 为错误信息
      copyFailed: "复制失败: {error}",
      editPrompt: "编辑内容:",
      toast: {
        noItemId: "无法获取条目ID",
        operationFailed: "操作失败，请重试",
        navigateFailed: "导航失败，请重试",
      },
    },
    expander: {
      pageTitle: "SnipJet - 文本扩展",
      filter: {
        title: "按分组筛选",
        ariaLabel: "按分组筛选",
        all: "全部分组",
        // {n} 为规则总数
        allWithCount: "全部分组 ({n})",
      },
      search: {
        placeholder: "搜索触发词...",
        inputAriaLabel: "搜索触发词",
        buttonTitle: "搜索 (Ctrl+F)",
        buttonAriaLabel: "搜索",
        closeAriaLabel: "关闭搜索",
      },
      help: {
        title: "使用说明",
        ariaLabel: "使用说明",
        // 说明条目：strong 为条目标题，desc 为其后的解释文字
        triggerWord: "触发词",
        triggerWordDesc: " - 输入关键词自动触发扩展",
        group: "分组",
        groupDesc: " - 点击标签编辑，用于归类管理",
        confirm: "确认",
        confirmDesc: " - 点击底部确认按钮或 Ctrl+S",
        search: "搜索",
        searchDesc: " - Ctrl+F 打开搜索框",
        esc: "Esc",
        escDesc: " - 取消更改并关闭窗口",
      },
      close: {
        title: "关闭",
        ariaLabel: "关闭窗口",
      },
      cancel: "取消",
      confirm: "确认",
      // 规则卡片
      rule: {
        triggerPlaceholder: "触发词",
        contentPlaceholder: "扩展后的内容",
        confirmAdd: "确认添加",
        delete: "删除",
        groupPlaceholder: "分组名...",
        prefixConflict: "前缀冲突：此触发词可能无法被触发",
      },
      // {name} 为分组名
      createGroup: "创建 \"{name}\"",
      // 空状态
      empty: {
        noMatch: "未找到匹配的规则",
        noMatchHint: "尝试其他搜索关键词",
        noGroupRules: "该分组暂无规则",
        noRules: "暂无文本扩展规则",
        noRulesHint: "在上方空卡片填写触发词与扩展内容，点击 ✔ 即可添加",
      },
      dialog: {
        cancel: "取消",
        confirm: "确定",
      },
      deleteDialog: {
        title: "删除规则",
        message: "确定要删除这条规则吗？",
      },
      discardDialog: {
        title: "放弃更改",
        message: "有未保存的更改，确定要放弃吗？",
      },
      prefixConflictDialog: {
        title: "前缀冲突警告",
        // {keys} 为存在前缀冲突的触发词列表
        message: "以下触发词可能无法被触发：{keys}\n\n这是因为存在更短的前缀触发词。是否仍要保存？",
      },
      toast: {
        deleted: "规则已删除",
        added: "规则已添加",
        required: "触发词和扩展内容不能为空",
        // {keys} 为重复的触发词列表
        duplicateKeys: "发现重复的触发词: {keys}",
        // {error} 为错误信息
        saveFailed: "保存失败: {error}",
      },
    },
    settings: {
      pageTitle: "SnipJet 设置",
      sidebar: {
        ariaLabel: "设置分区",
      },
      // 侧边栏分区名（同时用作顶部分区标题）
      section: {
        general: "常规",
        appearance: "外观",
        shortcuts: "快捷键",
        clipboard: "剪贴板",
        storage: "存储",
        advanced: "高级",
      },
      // 分区内的分组小标题
      blocks: {
        theme: "主题",
        text: "文字",
        listWindow: "列表与窗口",
        record: "记录",
        pasteFormat: "粘贴格式",
        autoCleanup: "自动清理",
        sync: "多端同步",
        mcp: "MCP 服务",
        decryptors: "AES 解密",
        performance: "性能",
        update: "软件更新",
      },
      close: {
        ariaLabel: "关闭窗口",
      },
      // 下拉框选项显示文字（option 的 value 不随语言变化）
      options: {
        theme: {
          light: "浅色",
          dark: "深色",
        },
        font: {
          systemDefault: "系统默认",
          // 次要字体空值（未设置）
          none: "未设置",
          // {name} 为字体名
          missing: "{name}（已不存在）",
        },
        animationSpeed: {
          off: "关闭",
          fast: "快速（240ms）",
          normal: "标准（480ms）",
        },
        updateSource: {
          github: "GitHub",
          gitee: "Gitee",
        },
      },
      // 数值控件的单位后缀
      units: {
        lines: "行",
        chars: "字符",
        percent: "%",
      },
      // 数值控件上下箭头的无障碍文案
      step: {
        increase: "增加",
        decrease: "减少",
      },
      general: {
        startupLaunch: "开机启动",
        startupLaunchDesc: "启动电脑时自动运行 SnipJet；保存设置后生效",
        startupStatus: "自启动状态",
        startupEnabled: "已启用",
        startupDisabled: "未启用",
        startupPathEmpty: "未注册自启动项",
        startupPathReset: "按当前位置重新注册自启动",
        startupPathUpdated: "已重新注册自启动",
        startupPathFailed: "重新注册自启动失败",
        language: "界面语言",
        currentVersion: "当前版本",
        installTypeInstaller: "安装版",
        installTypePortable: "便携版",
        updateRepo: "更新源仓库",
        updateRepoDesc: "留空使用官方仓库",
        updateSource: "更新源平台",
        updateSourceDesc: "选择 Release 所在平台（GitHub / Gitee）",
        checkUpdateBtn: "检查更新",
        checking: "正在从 {source} 检查更新…",
        upToDate: "已是最新版本（v{version}）· 来源 {source}",
        newVersion: "发现新版本 v{version}（当前 v{current}）",
        prerelease: "预发布",
        downloadDir: "下载目录",
        downloadDirDesc: "便携版更新包的保存位置，留空则用系统下载文件夹",
        downloadDirPick: "选择更新包下载目录",
        browse: "浏览",
        download: "下载",
        updateNow: "更新",
        downloading: "正在下载…",
        installing: "正在安装，程序即将重启…",
        downloadedTo: "已下载到 {path}，请自行替换旧版本",
        downloadedPortableZip: "已下载到 {path}，解压后用里面的 SnipJet.exe 覆盖旧版本即可",
        noAsset: "该版本没有可用的安装包",
        updateError: "更新失败：{error}",
      },
      appearance: {
        themeMode: "主题模式",
        followSystem: "跟随系统",
        themeModeHint: "仅决定当前编辑的配色",
        primaryColor: "界面主题色",
        primaryColorDesc: "按钮、选中项等界面强调色",
        favoriteColor: "收藏主题色",
        favoriteColorDesc: "收藏视图与卡片的强调色",
        fontFamily: "主要字体",
        fontFamilyDesc: "从系统已安装的字体中选择",
        fontFamilySecondary: "次要字体",
        fontFamilySecondaryDesc: "主要字体缺字形时使用",
        reset: "重置",
        fontSize: "基础字号",
        fontSizeDesc: "取值范围 10 ~ 20，可精确到 0.5",
        zoomLevel: "界面缩放",
        zoomLevelDesc: "等比缩放所有窗口，1 表示原始大小",
        latestPreviewLines: "最新条目预览行数",
        latestPreviewLinesDesc: "最新条目显示的文字行数",
        historyPreviewLines: "历史条目预览行数",
        historyPreviewLinesDesc: "其余条目显示的文字行数",
        previewMaxChars: "预览字符上限",
        previewMaxCharsDesc: "单条预览最多保留的字符数（100 ~ 2000）",
        imagePreviewSize: "图片预览大小",
        imagePreviewSizeDesc: "缩略图宽度占比，0 表示不显示",
        animationSpeed: "卡片动效",
        animationSpeedDesc: "粘贴 / 收藏 / 删除三类卡片反馈的时长；选关闭则即时生效",
      },
      shortcuts: {
        toggleInterface: "显示/隐藏界面",
        winVHelpLink: "如何把快捷键设为 Win+V？",
        winVHelpTitle: "禁用 Windows 原生的 Win+V",
        winVHelpIntro:
          "Win+V 是 Windows <strong>剪贴板历史</strong>的系统热键，会与这里的「显示/隐藏界面」冲突。只在系统设置里关闭「剪贴板历史记录」<strong>并不会释放该热键</strong>，需要通过<strong>注册表</strong>禁用。",
        winVHelpStep1:
          "按 <strong>Win + R</strong> 打开「运行」，输入 <strong>regedit</strong> 回车，打开注册表编辑器。",
        winVHelpStep2: "在顶部地址栏粘贴下面这行路径并回车，定位到：",
        winVHelpStep3:
          "在右侧空白处右键 → 新建 → <strong>字符串值(S)</strong>，命名为（区分大小写）：",
        winVHelpStep4:
          "双击该值，把「数值数据」设为 <strong>V</strong>。若原本已有内容（例如 AB），在<strong>末尾追加</strong> V（改为 ABV），<strong>不要删掉原有字母</strong>。",
        winVHelpStep5:
          "<strong>注销或重启电脑</strong>后生效。想恢复系统热键时，删掉其中的 V 或删除该值即可。",
        winVHelpNote:
          "提示：修改注册表有风险，请<strong>只按上述步骤</strong>操作，不要改动其它键值。",
        gotIt: "知道了",
        closeDialog: "关闭",
        functionPaste: "功能粘贴",
        reset: "重置",
        notSet: "未设置",
        placeholderIdle: "按下快捷键...",
        placeholderRecording: "请录制组合键...",
        quickPasteMode: "快捷粘贴修饰键",
        quickPasteModeDesc: "配合数字键 1~9 粘贴对应序数的历史项，用左侧重置键可禁用",
        rotatingPaste: "候选粘贴快捷键",
        rotatingPasteDesc: "从第 1 项开始依次轮转粘贴，留空可禁用",
        toastOccupied: "该快捷键已被占用",
        toastNeedModifier: "请同时按住修饰键（Ctrl / Alt / Shift / Win）再按目标键",
      },
      clipboard: {
        autoCopy: "自动监听",
        autoCopyDesc: "剪贴板变化时自动记录",
        stripFormatting: "去除格式",
        stripFormattingDesc: "粘贴时仅保留纯文本",
        usePandoc: "使用 Pandoc 粘贴 Markdown",
        usePandocDesc: "启用后以 Docx 粘贴，禁用则以 HTML 粘贴",
        pandocTemplatePath: "Pandoc 模板路径",
        pandocTemplatePathDesc: "自定义 Docx 模板路径，留空用默认模板",
      },
      storage: {
        cleanupIntro: "自动清理历史记录（收藏条目除外）。",
        cleanupByCount: "按条数清理",
        cleanupByCountDesc: "超过设定值时，删除最旧的非收藏条目",
        keepCount: "保留条数",
        keepCountDesc: "最多保留的历史条数",
        keepCountPlaceholder: "例如 500",
        cleanupByAge: "按时间清理",
        cleanupByAgeDesc: "删除超过指定天数的条目",
        keepDays: "保留天数",
        keepDaysDesc: "保留最近多少天的记录",
        keepDaysPlaceholder: "例如 30",
        syncIntro: "多端同步剪贴板历史、收藏与文本扩展规则：同步即合并，相同内容时间差小于 5 秒视为同一次复制忽略，手动删除也会同步到其他端。",
        syncSecurityHint: "同步服务默认无鉴权，请仅在可信内网 / Tailscale / VPN 中使用，或通过反向代理增加 TLS 与认证。",
        syncEnabled: "启用多端同步",
        syncEnabledDesc: "总开关：启用后按下方策略与远端合并数据；是否在本机提供同步服务由下方独立开关控制",
        syncServerEnabled: "本机监听服务端",
        syncServerEnabledDesc: "在本机启动内置同步服务（供其他设备连接及浏览器面板查看）；若使用独立部署的服务端，请关闭此项避免端口冲突",
        syncServerPort: "本机监听端口",
        syncServerPortDesc: "内置服务端口（0 = 不启动）；其他设备同步填这个端口，浏览器打开 http://本机IP:端口 查看面板",
        syncServerPortPlaceholder: "3210；0 = 不启动",
        syncRemoteHost: "远程地址",
        syncRemotePort: "远程端口",
        syncRemoteHostDesc: "要同步到的目标地址：本机填 127.0.0.1，其他设备填其局域网 IP 或 Tailscale IP（如 192.168.1.10）",
        syncRemoteHostPlaceholder: "127.0.0.1 或 192.168.1.10",
        syncRemotePortDesc: "目标设备同步服务的端口（独立服务端默认 3210）",
        syncProxy: "代理",
        syncProxyDesc: "可选 HTTP 代理，例如 http://127.0.0.1:7890；留空直连",
        syncMode: "同步频率方式",
        syncModeDesc: "按固定时间间隔同步，或每复制若干次触发一次同步",
        syncModeInterval: "按时间间隔",
        syncModeEvent: "按复制次数",
        syncInterval: "同步间隔（秒）",
        syncIntervalDesc: "每隔多少秒与远端合并一次（保存设置后立即生效）",
        syncEventThreshold: "每复制几次同步",
        syncEventThresholdDesc: "累计复制达到该次数后触发一次同步",
        syncMaxItems: "远端最多保存条数",
        syncMaxItemsDesc: "远端合并后最多保留的历史条数（收藏与文本扩展不受限）",
        syncTest: "连通性与辅助",
        syncTestDesc: "测试当前填写的远端地址 / 端口 / 代理是否可用；复制部署提示词或面板地址",
        syncTestBtn: "测试连接",
        syncTesting: "测试中…",
        syncTestOk: "连接成功 · 延迟 {latency}ms · 远端版本 {version} · 历史 {history} / 收藏 {favorites} / 规则 {expand}",
        syncTestFailed: "连接失败：{error}",
        syncCopyPrompt: "复制部署提示词",
        syncCopyPanel: "复制面板地址",
        syncCopied: "已复制到剪贴板",
        syncCopyFailed: "复制失败，请手动复制",
        syncNoPanel: "本机同步服务未运行，暂无面板地址",
        syncStatus: "同步状态",
        syncRunning: "服务运行中",
        syncStopped: "未运行",
        syncPanelUrl: "面板地址：{url}",
        syncPanelHint: "面板地址：http://本机IP:{port}",
        syncServerError: "本机服务启动失败：{error}",
        syncServerOffHint: "未启动本机监听服务",
        syncTargetHint: "同步目标：{host}:{port}",
        syncNow: "立即同步",
        syncDisabledToast: "请先启用多端同步并保存设置",
        syncSuccessToast: "同步完成：历史 {history} 条 / 收藏 {favorites} 条 / 文本扩展 {expand} 条",
        syncFailedToast: "同步失败：{error}",
      },
      advanced: {
        mcpIntro: "允许 AI 助手（如 Claude）访问并管理剪贴板历史。",
        mcpEnabled: "启用 MCP 服务",
        mcpEnabledDesc: "开启后 AI 助手可访问剪贴板历史",
        mcpPort: "服务端口",
        mcpPortDesc: "MCP 服务的监听端口",
        mcpStatus: "服务状态",
        mcpRunning: "运行中",
        mcpStopped: "未运行",
        searchScanLimit: "搜索扫描上限 (KB)",
        searchScanLimitDesc: "单条内容参与搜索的最大长度，留空用默认 1024 KB",
        searchScanLimitPlaceholder: "1024",
        decryptorsIntro: "对剪贴板中的加密 HTML 内容进行 AES 解密，直接以明文保存到历史记录。",
        decryptorsEnabled: "启用 AES 解密",
        decryptorsEnabledDesc: "复制加密 HTML 内容时自动用 AES 还原为明文，未命中或解密失败时按原内容保存",
        decryptorLarkKey: "AES 密钥",
        decryptorLarkKeyDesc: "64 位十六进制 AES-256 密钥，用于解密加密 HTML 内容",
        decryptorLarkKeyPlaceholder: "64 位十六进制 AES 密钥",
      },
      toast: {
        saved: "设置已保存",
      },
      cancel: "取消",
      confirm: "确定",
    },
  },
  en: {
    view: {
      favorites: "Favorites",
      history: "History",
      all: "All",
    },
    action: {
      favorite: "Favorite",
      unfavorite: "Unfavorite",
      edit: "Details / Edit",
      delete: "Delete",
      pasteAsPlainText: "Paste as Plain Text",
      showAll: "Show All",
      viewFavorites: "View Favorites",
    },
    empty: {
      noFavorites: "No favorites yet",
      noFavoritesHint: "Click the heart icon on a card to add favorites",
      noHistory: "No clipboard history",
      noHistoryHint: "Copied content will appear here",
      noFavoritesMatch: "No matching favorites found",
      noHistoryMatch: "No matching content found",
      // 空状态组件未显式传入文案时使用
      defaultText: "No clipboard history",
      defaultHint: "Copied content will appear here",
    },
    toast: {
      addedToFavorites: "Added to favorites",
      removedFromFavorites: "Removed from favorites",
    },
    // 主窗口工具栏（按钮 title / aria-label、搜索框 placeholder 等）
    toolbar: {
      pageTitle: "SnipJet - Clipboard Monitor",
      viewFavorites: "View Favorites",
      showAll: "Show All",
      expander: "Text Expansion",
      search: "Search",
      searchPlaceholder: "Search...",
      searchHistoryAriaLabel: "Search clipboard history",
      closeSearch: "Close search",
      pin: "Pin",
      pinWindowAriaLabel: "Pin window",
      settings: "Settings",
      close: "Close",
      closeWindowAriaLabel: "Close window",
      backToTop: "Back to top",
    },
    // 状态栏文案
    status: {
      initComplete: "Initialized",
      initializing: "Initializing...",
      loading: "Loading...",
      mockNoTauri: "Using mock data (Tauri not connected)",
      mockLoadFailed: "Using mock data (load failed)",
    },
    // 剪贴板条目相关
    item: {
      // {n} is the character count
      charCount: "{n} chars",
      unknownSize: "Unknown size",
      imageAlt: "Clipboard image",
      imageLoadFailed: "[Failed to load image]",
      // Tauri 未连接时的模拟条目内容
      mockContent: "No clipboard content yet...",
    },
    // 剪贴板条目右下角的格式标签
    // text / html / markdown / rtf 是格式简写，两种语言下取同一份值；
    // image / files / custom 是普通文案，按语言翻译
    format: {
      text: "TEXT",
      plain: "TEXT",
      html: "HTML",
      markdown: "MD",
      rtf: "RTF",
      image: "Image",
      files: "Files",
      custom: "Custom",
    },
    // 窗口标题与窗口操作提示
    window: {
      detailTitle: "Details",
      openFailed: "Unable to open new window",
      settingsTitle: "SnipJet Settings",
      expanderTitle: "SnipJet Text Expansion",
    },
    // 主窗口发往查看器窗口的导航提示
    navigation: {
      notFound: "Unable to get the full content of this clipboard item",
      noMoreItems: "No more items to navigate",
      failed: "Navigation failed, please try again",
    },
    reader: {
      pageTitle: "SnipJet - Content Viewer",
      view: {
        render: "Preview",
        text: "Text",
        source: "Source",
      },
      close: {
        title: "Close",
        ariaLabel: "Close window",
      },
      nav: {
        prev: "Previous",
        next: "Next",
      },
      favorite: {
        add: "Add to favorites",
        remove: "Remove from favorites",
      },
      // {n} is the character count
      charCount: {
        selected: "{n} selected",
        total: "{n} chars",
      },
      unknown: "Unknown",
      image: {
        alt: "Clipboard image",
        // {w} width, {h} height
        dimensions: "Dimensions: {w} × {h}",
        // {s} formatted size text
        size: "Size: {s}",
        // {error} error message
        loadFailed: "[Failed to load image: {error}]",
      },
      contentUnavailable: "Unable to read content or the content has expired.",
      saved: "Saved!",
      copied: "Copied!",
      // {error} error message
      copyFailed: "Copy failed: {error}",
      editPrompt: "Edit content:",
      toast: {
        noItemId: "Unable to get item ID",
        operationFailed: "Operation failed, please try again",
        navigateFailed: "Navigation failed, please try again",
      },
    },
    expander: {
      pageTitle: "SnipJet - Text Expansion",
      filter: {
        title: "Filter by group",
        ariaLabel: "Filter by group",
        all: "All Groups",
        // {n} 为规则总数
        allWithCount: "All Groups ({n})",
      },
      search: {
        placeholder: "Search triggers...",
        inputAriaLabel: "Search triggers",
        buttonTitle: "Search (Ctrl+F)",
        buttonAriaLabel: "Search",
        closeAriaLabel: "Close search",
      },
      help: {
        title: "Help",
        ariaLabel: "Help",
        // 说明条目：strong 为条目标题，desc 为其后的解释文字
        triggerWord: "Trigger",
        triggerWordDesc: " - Type a keyword to trigger an expansion automatically",
        group: "Group",
        groupDesc: " - Click the tag to edit; used to organize rules",
        confirm: "Confirm",
        confirmDesc: " - Click the confirm button at the bottom or press Ctrl+S",
        search: "Search",
        searchDesc: " - Press Ctrl+F to open the search box",
        esc: "Esc",
        escDesc: " - Discard changes and close the window",
      },
      close: {
        title: "Close",
        ariaLabel: "Close window",
      },
      cancel: "Cancel",
      confirm: "Confirm",
      // 规则卡片
      rule: {
        triggerPlaceholder: "Trigger",
        contentPlaceholder: "Expanded content",
        confirmAdd: "Confirm add",
        delete: "Delete",
        groupPlaceholder: "Group name...",
        prefixConflict: "Prefix conflict: this trigger may not be triggered",
      },
      // {name} 为分组名
      createGroup: "Create \"{name}\"",
      // 空状态
      empty: {
        noMatch: "No matching rules found",
        noMatchHint: "Try a different search keyword",
        noGroupRules: "No rules in this group",
        noRules: "No text expansion rules",
        noRulesHint: "Fill in the trigger and expanded content in the empty card above, then click ✔ to add",
      },
      dialog: {
        cancel: "Cancel",
        confirm: "OK",
      },
      deleteDialog: {
        title: "Delete Rule",
        message: "Are you sure you want to delete this rule?",
      },
      discardDialog: {
        title: "Discard Changes",
        message: "You have unsaved changes. Are you sure you want to discard them?",
      },
      prefixConflictDialog: {
        title: "Prefix Conflict Warning",
        // {keys} 为存在前缀冲突的触发词列表
        message: "The following triggers may not be triggered: {keys}\n\nThis is because shorter prefix triggers exist. Save anyway?",
      },
      toast: {
        deleted: "Rule deleted",
        added: "Rule added",
        required: "Trigger and expanded content cannot be empty",
        // {keys} 为重复的触发词列表
        duplicateKeys: "Found duplicate triggers: {keys}",
        // {error} 为错误信息
        saveFailed: "Save failed: {error}",
      },
    },
    settings: {
      pageTitle: "SnipJet Settings",
      sidebar: {
        ariaLabel: "Settings sections",
      },
      // 侧边栏分区名（同时用作顶部分区标题）
      section: {
        general: "General",
        appearance: "Appearance",
        shortcuts: "Shortcuts",
        clipboard: "Clipboard",
        storage: "Storage",
        advanced: "Advanced",
      },
      // 分区内的分组小标题
      blocks: {
        theme: "Theme",
        text: "Text",
        listWindow: "List & Window",
        record: "Recording",
        pasteFormat: "Paste Format",
        autoCleanup: "Auto Cleanup",
        sync: "Multi-device Sync",
        mcp: "MCP Service",
        decryptors: "AES Decryption",
        performance: "Performance",
        update: "Software Update",
      },
      close: {
        ariaLabel: "Close window",
      },
      // 下拉框选项显示文字（option 的 value 不随语言变化）
      options: {
        theme: {
          light: "Light",
          dark: "Dark",
        },
        font: {
          systemDefault: "System Default",
          // Empty value of the secondary font (not enabled)
          none: "Not set",
          // {name} 为字体名
          missing: "{name} (missing)",
        },
        animationSpeed: {
          off: "Off",
          fast: "Fast (240ms)",
          normal: "Normal (480ms)",
        },
        updateSource: {
          github: "GitHub",
          gitee: "Gitee",
        },
      },
      // 数值控件的单位后缀
      units: {
        lines: "lines",
        chars: "chars",
        percent: "%",
      },
      // 数值控件上下箭头的无障碍文案
      step: {
        increase: "Increase",
        decrease: "Decrease",
      },
      general: {
        startupLaunch: "Launch at Startup",
        startupLaunchDesc: "Run SnipJet automatically when the computer starts; takes effect after saving",
        startupStatus: "Startup Status",
        startupEnabled: "Enabled",
        startupDisabled: "Disabled",
        startupPathEmpty: "Not registered",
        startupPathReset: "Re-register startup entry at the current location",
        startupPathUpdated: "Startup entry re-registered",
        startupPathFailed: "Failed to re-register startup entry",
        language: "Interface Language",
        currentVersion: "Current Version",
        installTypeInstaller: "Installed",
        installTypePortable: "Portable",
        updateRepo: "Repository",
        updateRepoDesc: "Leave empty to use the official repository",
        updateSource: "Source Platform",
        updateSourceDesc: "Platform that hosts the releases (GitHub / Gitee)",
        checkUpdateBtn: "Check for Updates",
        checking: "Checking for updates from {source}…",
        upToDate: "You are on the latest version (v{version}) · Source: {source}",
        newVersion: "New version v{version} available (current v{current})",
        prerelease: "Pre-release",
        downloadDir: "Download Folder",
        downloadDirDesc: "Where the portable update package is saved; defaults to your Downloads folder",
        downloadDirPick: "Choose a folder for the update package",
        browse: "Browse",
        download: "Download",
        updateNow: "Update",
        downloading: "Downloading…",
        installing: "Installing, the app will restart shortly…",
        downloadedTo: "Downloaded to {path}; replace the old version manually",
        downloadedPortableZip: "Downloaded to {path}; extract the archive and overwrite the old SnipJet.exe",
        noAsset: "No installable package found in this release",
        updateError: "Update failed: {error}",
      },
      appearance: {
        themeMode: "Theme Mode",
        followSystem: "Follow System",
        themeModeHint: "Only selects the color set being edited",
        primaryColor: "Accent Color",
        primaryColorDesc: "Accent color for buttons and selected items",
        favoriteColor: "Favorite Accent Color",
        favoriteColorDesc: "Accent color for the favorites view and cards",
        fontFamily: "Primary Font",
        fontFamilyDesc: "Choose from fonts installed on the system",
        fontFamilySecondary: "Secondary Font",
        fontFamilySecondaryDesc: "Used when the primary font lacks a glyph",
        reset: "Reset",
        fontSize: "Base Font Size",
        fontSizeDesc: "Range 10 ~ 20, step 0.5",
        zoomLevel: "Interface Zoom",
        zoomLevelDesc: "Scale all windows proportionally; 1 means the original size",
        latestPreviewLines: "Preview Lines for Latest Item",
        latestPreviewLinesDesc: "Text lines shown for the latest item",
        historyPreviewLines: "Preview Lines for History Items",
        historyPreviewLinesDesc: "Text lines shown for the remaining items",
        previewMaxChars: "Preview Character Limit",
        previewMaxCharsDesc: "Maximum characters kept per preview (100 ~ 2000)",
        imagePreviewSize: "Image Preview Size",
        imagePreviewSizeDesc: "Thumbnail width percentage; 0 hides the preview",
        animationSpeed: "Card Animations",
        animationSpeedDesc: "Duration for paste / favorite / delete card feedback; Off = immediate",
      },
      shortcuts: {
        toggleInterface: "Show / Hide Interface",
        winVHelpLink: "How to set the shortcut to Win+V?",
        winVHelpTitle: "Disable the native Windows Win+V",
        winVHelpIntro:
          "Win+V is the system hotkey for Windows <strong>clipboard history</strong> and conflicts with \"Show / Hide Interface\". Turning off \"Clipboard history\" in Windows Settings <strong>does not release the hotkey</strong> — you must disable it via the <strong>registry</strong>.",
        winVHelpStep1:
          "Press <strong>Win + R</strong> to open Run, type <strong>regedit</strong> and press Enter to open Registry Editor.",
        winVHelpStep2:
          "Paste the path below into the address bar and press Enter to navigate to:",
        winVHelpStep3:
          "Right-click an empty area on the right → New → <strong>String Value</strong>, and name it (case-sensitive):",
        winVHelpStep4:
          "Double-click the value and set its data to <strong>V</strong>. If it already has content (e.g. AB), <strong>append</strong> V (making it ABV) and <strong>do not remove the existing letters</strong>.",
        winVHelpStep5:
          "It takes effect after you <strong>sign out or restart</strong>. To restore the system hotkey, remove the V or delete the value.",
        winVHelpNote:
          "Note: editing the registry carries risk — <strong>follow the steps above only</strong> and do not change other entries.",
        gotIt: "Got it",
        closeDialog: "Close",
        functionPaste: "Function Paste",
        reset: "Reset",
        notSet: "Not set",
        placeholderIdle: "Press a shortcut...",
        placeholderRecording: "Recording keys...",
        quickPasteMode: "Quick Paste Modifier Key",
        quickPasteModeDesc: "Press with number keys 1-9 to paste that history item; use the reset button on the left to disable",
        rotatingPaste: "Rotating Paste Shortcut",
        rotatingPasteDesc: "Paste history items in turn starting from the first; leave empty to disable",
        toastOccupied: "This shortcut is already in use",
        toastNeedModifier: "Hold a modifier key (Ctrl / Alt / Shift / Win) together with the target key",
      },
      clipboard: {
        autoCopy: "Auto Monitor",
        autoCopyDesc: "Record automatically when the clipboard changes",
        stripFormatting: "Strip Formatting",
        stripFormattingDesc: "Paste as plain text only",
        usePandoc: "Use Pandoc to Paste Markdown",
        usePandocDesc: "Paste as Docx when enabled, otherwise as HTML",
        pandocTemplatePath: "Pandoc Template Path",
        pandocTemplatePathDesc: "Custom Docx template path; empty uses the default",
      },
      storage: {
        cleanupIntro: "History is cleaned up automatically (favorites are never removed).",
        cleanupByCount: "Clean up by Count",
        cleanupByCountDesc: "Delete the oldest non-favorite items above the threshold",
        keepCount: "Keep Count",
        keepCountDesc: "Maximum number of entries to keep",
        keepCountPlaceholder: "e.g. 500",
        cleanupByAge: "Clean up by Age",
        cleanupByAgeDesc: "Delete items older than the given number of days",
        keepDays: "Keep Days",
        keepDaysDesc: "How many recent days to keep",
        keepDaysPlaceholder: "e.g. 30",
        syncIntro: "Sync clipboard history, favorites and text expander rules across devices. Sync is a merge; identical content within 5 seconds is treated as the same copy and ignored, and manual deletions are synced too.",
        syncSecurityHint: "The sync server has no authentication by default. Use it only on a trusted LAN / Tailscale / VPN, or put TLS and auth behind a reverse proxy.",
        syncEnabled: "Enable Multi-device Sync",
        syncEnabledDesc: "Master switch: merge data with the remote by the policy below; hosting a local sync server is controlled separately below",
        syncServerEnabled: "Local Sync Server",
        syncServerEnabledDesc: "Run the built-in sync server on this device for other devices and the web panel. Turn it off when using a standalone server to avoid port conflicts",
        syncServerPort: "Local Listening Port",
        syncServerPortDesc: "Built-in server port (0 = disabled); other devices use this port, open http://<local-ip>:<port> for the web panel",
        syncServerPortPlaceholder: "3210; 0 = disabled",
        syncRemoteHost: "Remote Host",
        syncRemotePort: "Remote Port",
        syncRemoteHostDesc: "Target to sync with: 127.0.0.1 for this device, or the LAN / Tailscale IP of another device (e.g. 192.168.1.10)",
        syncRemoteHostPlaceholder: "127.0.0.1 or 192.168.1.10",
        syncRemotePortDesc: "Port of the target sync server (standalone server defaults to 3210)",
        syncProxy: "Proxy",
        syncProxyDesc: "Optional HTTP proxy, e.g. http://127.0.0.1:7890; leave empty for direct connection",
        syncMode: "Sync Trigger Mode",
        syncModeDesc: "Sync at a fixed interval, or after every N clipboard copies",
        syncModeInterval: "By Interval",
        syncModeEvent: "By Copy Count",
        syncInterval: "Interval (seconds)",
        syncIntervalDesc: "How often to merge with the remote (takes effect immediately after saving)",
        syncEventThreshold: "Sync Every N Copies",
        syncEventThresholdDesc: "Trigger a sync after this many clipboard copies",
        syncMaxItems: "Remote Max Items",
        syncMaxItemsDesc: "Maximum history items kept on the remote after merge (favorites and rules are not limited)",
        syncTest: "Connection & Helpers",
        syncTestDesc: "Test the current remote host / port / proxy; copy the deploy prompt or panel URL",
        syncTestBtn: "Test Connection",
        syncTesting: "Testing…",
        syncTestOk: "Connected · {latency}ms · remote v{version} · {history} history / {favorites} favorites / {expand} rules",
        syncTestFailed: "Connection failed: {error}",
        syncCopyPrompt: "Copy Deploy Prompt",
        syncCopyPanel: "Copy Panel URL",
        syncCopied: "Copied to clipboard",
        syncCopyFailed: "Copy failed, please copy manually",
        syncNoPanel: "Local sync server is not running; no panel URL",
        syncStatus: "Sync Status",
        syncRunning: "Server running",
        syncStopped: "Not running",
        syncPanelUrl: "Panel: {url}",
        syncPanelHint: "Panel: http://<local-ip>:{port}",
        syncServerError: "Local server failed to start: {error}",
        syncServerOffHint: "Local listening server is off",
        syncTargetHint: "Target: {host}:{port}",
        syncNow: "Sync Now",
        syncDisabledToast: "Enable multi-device sync and save settings first",
        syncSuccessToast: "Sync complete: {history} history / {favorites} favorites / {expand} rules",
        syncFailedToast: "Sync failed: {error}",
      },
      advanced: {
        mcpIntro: "Let AI assistants (such as Claude) access and manage your clipboard history.",
        mcpEnabled: "Enable MCP Service",
        mcpEnabledDesc: "AI assistants can access clipboard history when enabled",
        mcpPort: "Service Port",
        mcpPortDesc: "Listening port of the MCP service",
        mcpStatus: "Service Status",
        mcpRunning: "Running",
        mcpStopped: "Not running",
        searchScanLimit: "Search Scan Limit (KB)",
        searchScanLimitDesc: "Maximum length of an item included in search; empty uses 1024 KB",
        searchScanLimitPlaceholder: "1024",
        decryptorsIntro: "Decrypt encrypted HTML content on the clipboard with AES and store it as plain text.",
        decryptorsEnabled: "Enable AES Decryption",
        decryptorsEnabledDesc: "Automatically restore encrypted HTML messages with AES; unmatched or failed items are stored as-is",
        decryptorLarkKey: "AES Key",
        decryptorLarkKeyDesc: "64-character hex AES-256 key used to decrypt encrypted HTML content",
        decryptorLarkKeyPlaceholder: "64-character hex AES key",
      },
      toast: {
        saved: "Settings saved",
      },
      cancel: "Cancel",
      confirm: "OK",
    },
  },
};

// 当前语言设置（默认英语，用户可在设置里切换）
let _currentLocale = "en";

// 语言 -> <html lang> 取值（供无障碍与浏览器断词使用）
const HTML_LANG = { cn: "zh-CN", en: "en" };

// 同步 <html lang>
function syncHtmlLang() {
  document.documentElement.lang = HTML_LANG[_currentLocale] || HTML_LANG.cn;
}

// 获取当前翻译
function getTranslations() {
  return translations[_currentLocale] || translations.cn;
}

// 获取翻译后的字符串
export function t(key) {
  const trans = getTranslations();
  const keys = key.split(".");
  let value = trans;
  for (const k of keys) {
    value = value?.[k];
  }
  return value ?? key;
}

// 获取当前语言设置
export function getLocale() {
  return _currentLocale;
}

// 设置语言
export function setLocale(locale) {
  if (translations[locale]) {
    _currentLocale = locale;
    syncHtmlLang();
  }
}

// 把 HTML 中 data-i18n* 标注的静态文案替换为当前语言，并同步 <html lang>。
// 支持：data-i18n（文本）、data-i18n-html（含 <strong> 等标记的文案）、
// data-i18n-title、data-i18n-aria-label、data-i18n-placeholder
export function applyI18n(root = document) {
  root.querySelectorAll("[data-i18n]").forEach((el) => {
    el.textContent = t(el.dataset.i18n);
  });

  // 文案里带 <strong> 等简单标记时用 innerHTML 渲染（文案均在本地 i18n 表中，可信）
  root.querySelectorAll("[data-i18n-html]").forEach((el) => {
    el.innerHTML = t(el.dataset.i18nHtml);
  });

  const attrMap = {
    "data-i18n-title": "title",
    "data-i18n-aria-label": "aria-label",
    "data-i18n-placeholder": "placeholder",
  };
  Object.entries(attrMap).forEach(([dataAttr, attr]) => {
    root.querySelectorAll(`[${dataAttr}]`).forEach((el) => {
      el.setAttribute(attr, t(el.getAttribute(dataAttr)));
    });
  });

  syncHtmlLang();
}

// 从 localStorage 加载语言设置
export function loadLocaleFromSettings() {
  try {
    const saved = localStorage.getItem("snipjet-settings");
    if (saved) {
      const settings = JSON.parse(saved);
      const lang = settings?.interface?.language;
      if (lang && translations[lang]) {
        _currentLocale = lang;
      }
    }
  } catch (e) {
    // ignore
  }
  syncHtmlLang();
}

// 快捷访问别名
export { t as i18n };