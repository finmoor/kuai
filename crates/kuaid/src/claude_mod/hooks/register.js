// Kuai 带进 Claude Code 的小 mod：别的 mod 画的横条、面板，上下文的明细，写成文件给 kuaid 读（见 `mods.rs`）。
// 只看不改：别人画的照原样交回，自己出了错也不耽误它们。
// 钩子里只记下要写什么，由 `session.start` 起的定时器写：钩子返回以后再做的事不一定做得完。

/** 面板照这么宽要：对话页右侧栏放得下的格数 */
const COLUMNS = 48
/** 隔多久写一次（毫秒） */
const PACE = 700
/** 一轮没完时明细最多多久算一次；起来以后哪几个时刻各算一次（MCP 服务陆续连上） */
const REST = 15000
const EARLY = [0, 3000, 8000, 20000]
/** 一份超过这么多字的不写 */
const MOST = 400000

/** 开着的面板，`谁的/哪个` → 画面；各个编号关过几次 */
const panes = new Map()
const closed = new Map()
/** 各份文件：写过的、要写的 */
const files = {}
let writing = false
/** 要算明细了；上次是什么时候算的 */
let due = false
let measured = 0

function put(name, value) {
  const file = (files[name] ??= { text: '', next: '' })
  file.next = JSON.stringify(value)
}

async function measure($) {
  const { context } = await $.session.usage({ breakdown: 'summary' })
  const all = context.breakdown
  if (!all) return
  // 刚起来、MCP 服务还没连上时一个工具也没有：先不说
  const started = measured > 0
  put('context', {
    used: all.totalTokens,
    max: all.rawMaxTokens,
    parts: all.categories.map(one => ({ id: one.id ?? '', name: one.name, tokens: one.tokens, kind: one.kind })),
    files: all.memoryFiles.map(one => ({ name: one.path, tokens: one.tokens })),
    ...((started || all.mcpTools.length > 0) && {
      tools: all.mcpTools.map(one => ({ name: one.name, server: one.serverName, tokens: one.tokens, loaded: one.isLoaded })),
    }),
    skills: (all.skills?.skillFrontmatter ?? []).map(one => ({ name: one.name, tokens: one.tokens })),
    agents: all.agents.map(one => ({ name: one.agentType, tokens: one.tokens })),
  })
}

async function flush($, folder) {
  if (writing) return
  writing = true
  try {
    if (due) {
      due = false
      await measure($).catch(() => {})
      measured = await $.clock.now()
    }
    for (const [name, file] of Object.entries(files)) {
      const text = file.next
      if (text === file.text) continue
      if (text.length <= MOST) {
        await $.fs.write(`${folder}.${name}.json.tmp`, text)
        await $.fs.rename(`${folder}.${name}.json.tmp`, `${folder}.${name}.json`)
      }
      file.text = text
    }
  } catch {
    // 写不了（kuaid 正在读）：下一次再写
  } finally {
    writing = false
  }
}

export const register = on => {
  on('session.start', async ($, e, next) => {
    const started = await next(e)
    // 会话的编号；不是在 Kuai 里开的没有，什么也不写
    const term = (await $.env.get('KUAI_TERM')) ?? ''
    if (!/^\w+$/.test(term)) return started
    const folder = `${$.plugin.root}/../../mods/${term}`
    $.clock.every(PACE, () => flush($, folder))
    for (const wait of EARLY) {
      $.clock.after(wait + 1, () => {
        due = true
      })
    }
    return started
  })
  on('session.measure', async ($, e, next) => {
    if ((await $.clock.now()) - measured >= REST) due = true
    return next(e)
  })
  on('turn.complete', async ($, e, next) => {
    const done = await next(e)
    if (e.agentId === undefined) due = true
    return done
  })

  on('ui.render', { component: 'AbovePromptList' }, ($, e, next) => {
    const { rows, isCollapsed, hasSurvey } = e.props
    if (e.surface === 'terminal' && !hasSurvey) put('band', isCollapsed ? [] : rows.map(row => row.tree))
    return next(e)
  })

  on('ui.render', { component: 'Pane', plugin: '*' }, async ($, e, next) => {
    if (e.surface !== 'terminal') return next(e)
    const before = closed.get(e.requestId)
    let tree
    try {
      tree = await next({ ...e, props: { ...e.props, bodyColumns: COLUMNS } })
    } catch {
      // 它不肯照别的宽度画：用终端里的
    }
    // 后问终端要的：有的 mod 记着上一次画多宽
    const own = await next(e)
    // 画着的时候关掉了的不要
    if (closed.get(e.requestId) === before) {
      const key = `${e.plugin}/${e.requestId}`
      panes.set(key, { key, title: e.props.title, tree: tree ?? own })
      put('panes', [...panes.values()])
    }
    return own
  })
  on('ui.close', async ($, e, next) => {
    const done = await next(e)
    closed.set(e.id, (closed.get(e.id) ?? 0) + 1)
    for (const key of [...panes.keys()]) {
      if (key.endsWith(`/${e.id}`)) panes.delete(key)
    }
    put('panes', [...panes.values()])
    return done
  }).catch(($, e, next) => next(e))
}
