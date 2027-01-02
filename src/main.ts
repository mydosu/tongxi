import { ld, relabel, setLeader } from './leader';
import { holdAnchor } from './anchor';
import { emit, hasRemoteToken, invoke, isRemote, isShell, isTauri, listen, onRemoteReconnect, REPAIR_URL } from './transport';
import { getCurrentWindow } from '@tauri-apps/api/window';
import type { Agent, BrainOverview, ProjectTeamMessage, ChatQuestion, Inquiry, PendingChatQuestion, AppInfo, Conversation, ConversationDetail, Discussion, Message, NativeSession, Project, RemoteGatewayStatus, RunRecord, RuntimeSnapshot, ServiceCheckResult, ServiceInfo, ServiceUpdateStatus } from './types';
import { bindingDialog, projectTeamMessageHtml, projectTeamMessages } from './project_ui';
import { modelOptionsHtml, modelProviders, providerOptionsHtml, selectedProvider } from './model_select';
import { captureThoughtScroll, restoreThoughtScroll } from './thought_scroll';
import { morphChildren, patchMessage } from './live_patch';
import { plainThought, steerIds, thoughtFlow, type FlowPart } from './thought_flow';
import { agentMarkdown } from './agent_markdown';
import { agentTimeline } from './agent_timeline';
import { AgentTranscript } from './agent_transcript';
import { agentChatChrome, agentEmpty, projectAgentPage } from './project_agent_view';
import { IGNORED_ANSWER, inquiryPage } from './project_inquiries';
import { bindPlanFlow, brainJobsPage, fillFold, jobLive, modelText, planSection, revealPlanNode } from './project_brain_jobs';
import { installMessageMenu } from './message_menu';
import { projectSettings } from './project_settings';
import { applyTheme, backdropHtml, themePicker } from './theme_picker';
import { baseAgent, isBrain, isSeat, seatSlot } from './seats';
import { autoConnect, companionDialog, rememberPick, confirmInstall, runSetup, scanAgents, scanned, setAutoConnect, setupBanner, setupLine, shrink } from './agent_setup';
import { answerDialog, questionCard, visibleQuestionReply } from './chat_questions';
import { toolActivity, toolLine, captureToolState, restoreToolState } from './tool_activity';
import { mountAnswerFiles, mountAttachments, hydrateAttachments, composeMessage, submittedAttachments, attachmentText, attachmentHtml, attachmentsBusy } from './attachments';
import { fogOut, glide, measure, watchArrivals } from './motion';
import { folderButton } from './folder_picker';
import './styles.css';
import './agent_transcript.css';
import './theme.css';
import './tooltip';
import './mobile.css';

const app = document.querySelector<HTMLDivElement>('#app')!;
const icons: Record<string, string> = {
  plus: '<path d="M12 5v14M5 12h14"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  history: '<path d="M3.5 12a8.5 8.5 0 1 0 2.5-6"/><path d="M3 4v4h4"/><path d="M12 8v4.5l3 2"/>',
  external: '<path d="M14 4h6v6"/><path d="M20 4l-9 9"/><path d="M19 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1h5"/>',
  terminal: '<rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="m7.5 9.5 3 2.5-3 2.5M12.5 15h4"/>',
  search: '<circle cx="10.5" cy="10.5" r="6.5"/><path d="m16 16 4 4"/>',
  chat: '<path d="M21 11.5a8.5 8.5 0 0 1-8.5 8.5H4l-2 2v-9.5A8.5 8.5 0 0 1 10.5 4h2A8.5 8.5 0 0 1 21 11.5Z"/>',
  group: '<circle cx="9" cy="8" r="3"/><path d="M3 21v-2a6 6 0 0 1 12 0v2M16 5a3 3 0 0 1 0 6m2 4a5 5 0 0 1 3 5"/>',
  more: '<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>',
  archive: '<path d="M4 8v12h16V8M3 4h18v4H3zM9 12h6"/>',
  arrow: '<path d="M5 12h14m-6-6 6 6-6 6"/>',
  back: '<path d="m15 6-6 6 6 6"/>',
  settings: '<rect x="4" y="4" width="16" height="16" rx="4"/><path d="M8 8h8M8 12h8M8 16h5"/>',
  check: '<path d="m5 12 4 4L19 6"/>',
  lock: '<rect x="5" y="10" width="14" height="11" rx="3"/><path d="M8 10V7a4 4 0 0 1 8 0v3M12 14v3"/>',
  close: '<path d="m6 6 12 12M6 18 18 6"/>',
  edit: '<path d="m15 5 4 4M4 20l5-1L20 8l-4-4L5 15z"/>',
  palette: '<path d="M12 3a9 9 0 1 0 0 18c1.2 0 1.8-.8 1.8-1.7 0-1.2-1-1.6-1-2.6 0-.9.7-1.6 1.6-1.6H17a4 4 0 0 0 4-4C21 6.6 17 3 12 3Z"/><circle cx="7.5" cy="11" r="1"/><circle cx="10" cy="7" r="1"/><circle cx="15" cy="7.5" r="1"/>',
  panel: '<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M15 4v16"/>',
  camera: '<path d="M4 8.5A2.5 2.5 0 0 1 6.5 6h1.3l1.4-2h5.6l1.4 2h1.3A2.5 2.5 0 0 1 20 8.5v8a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 16.5z"/><circle cx="12" cy="12.5" r="3.2"/>',
};
const icon = (name: string, className = '') => `<svg class="icon ${className}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${icons[name] || icons.chat}</svg>`;
const escape = (value: string | number) => String(value).replace(/[&<>"']/g, char => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[char]!));
// 陪伴上传了头像就用头像（data URL 只含 base64 字符，可以直接放进 style）。
const portrait = (agent: Agent) => agent.avatar && /^data:image\/[a-z+]+;base64,[A-Za-z0-9+/=]+$/.test(agent.avatar) ? agent.avatar : '';
/// 纯色头像：avatar 存的是 `color:#rrggbb`，字取成员本身名字的首字（改名后跟着变）。
const solidColor = (agent: Agent) => /^color:#[0-9a-f]{6}$/i.test(agent.avatar || '') ? agent.avatar!.slice(6) : '';
const avatar = (agent: Agent, size = '', numbered = true) => solidColor(agent) ? `<span class="avatar solid ${size}${numbered && seatNumber(agent.id) ? ' seat' : ''}" style="background:${solidColor(agent)}" aria-hidden="true">${escape(globalMember(baseAgent(agent.id)).name[0] || '·')}${numbered && seatNumber(agent.id) ? `<i class="seat-badge">${seatNumber(agent.id)}</i>` : ''}</span>` : portrait(agent) ? `<span class="avatar albion-portrait ${size}${numbered && seatNumber(agent.id) ? ' seat' : ''}" style="background-image:url('${portrait(agent)}')" aria-hidden="true">${numbered && seatNumber(agent.id) ? `<i class="seat-badge">${seatNumber(agent.id)}</i>` : ''}</span>` : numbered && seatNumber(agent.id) ? `<span class="avatar ${escape(agent.accent)} ${size} seat" aria-hidden="true">${globalMember(baseAgent(agent.id)).name[0]}<i class="seat-badge">${seatNumber(agent.id)}</i></span>` : `<span class="avatar ${escape(agent.accent)} ${size}" aria-hidden="true">${globalMember(agent.id).name[0]}</span>`;
/// 同一成员在当前项目里开了多个会话时的编号（1、2、3…）；只有一个会话就不编号。
const seatNumber = (id: string) => isSeat(id) ? seatSlot(id) : detail?.project_agent_chats?.some(chat => isSeat(chat.agent_id) && !isBrain(chat.agent_id) && baseAgent(chat.agent_id) === id) ? '1' : '';
const brand = `<img class="brand-mark" src="${new URL('./assets/brand.svg', import.meta.url).href}" alt="">`;

let agents: Agent[] = [];
let info: AppInfo | null = null;
let conversations: Conversation[] = [];
let detail: ConversationDetail | null = null;
let selectedId = localStorage.getItem('hub.selected') || '';
/// 回复区下一帧的重画（见 paintLiveMessages）；正在显示的消息列表属于哪个会话（同一会话重画时保留滚动位置）。
let liveFrame = 0;
let shownConversation = '';
let listPaused = false;
let listTop = 0;
let hudActive = false;
let filter: 'all' | 'direct' | 'group' = 'all';
let archived = false;
let search = '';
let screen: 'chat' | 'services' = 'chat';
let listGeneration = 0;
let detailGeneration = 0;
let sending = false;
let settingsAgentId = '';
// 本机 Hermes profile（会话设置栏里按会话选）；null＝还没读过。
let hermesProfileInfo: { current: string | null; options: string[] } | null = null;
const liveProviderSelection: Record<string, string> = {};
let settingsPending = 0;
let settingsQueue: Promise<void> = Promise.resolve();
const effortLabels: Record<string, string> = { none: '关闭思考', off: '关闭思考', minimal: '最少', low: '低', medium: '中', high: '高', xhigh: '很高', max: '最大', ultra: 'Ultra' };
let searchTimer: ReturnType<typeof setTimeout>;
let toastTimer: ReturnType<typeof setTimeout>;
let pendingSave: { conversationId: string; messageId: string; content: string } | null = null;
const emptyRuntime = (): RuntimeSnapshot => ({ revision: 0, connection: 'disconnected', executable: null, version: null, error: null, active: null, models: [], default_model: null, default_effort: null });
// 席位（codex-win-2 …）和底层成员共用同一个原生连接，读写都落到底层成员上。
const runtimes: Record<string, RuntimeSnapshot> = new Proxy<Record<string, RuntimeSnapshot>>({ 'codex-win': emptyRuntime(), 'hermes-win': emptyRuntime(), 'dsh-win': emptyRuntime(), 'claude-win': emptyRuntime(), 'opencode-win': emptyRuntime(), 'antigravity-win': emptyRuntime(), 'albion-wsl': emptyRuntime() }, {
  get: (target, key) => typeof key === 'string' ? target[baseAgent(key)] : undefined,
  set: (target, key, value) => { target[baseAgent(String(key))] = value; return true; },
});

const currentAgentId = () => detail?.conversation.kind === 'direct' ? detail.conversation.members[0] : detail?.conversation.kind === 'group' && activeProjectModule !== 'team' ? activeProjectModule : 'codex-win';
const activeProjectAgent = () => detail?.conversation.kind === 'group' && detail.project && activeProjectModule !== 'team' && detail.project_agent_chats.some(chat => chat.agent_id === activeProjectModule) ? activeProjectModule : null;
const currentRuntime = () => runtimes[currentAgentId()] || emptyRuntime();
const harnessKey = (agent = currentAgentId(), id = baseAgent(agent)) => id === 'hermes-win' ? 'hermes' : id === 'dsh-win' ? 'dsh' : id === 'claude-win' ? 'claude' : id === 'opencode-win' ? 'opencode' : id === 'antigravity-win' ? 'antigravity' : id === 'albion-wsl' ? 'albion' : 'codex';
const busySnapshot = (snapshot: RuntimeSnapshot) => runsOf(snapshot).some(liveRun);
type NativeRun = NonNullable<RuntimeSnapshot['active']>;
/// 一个成员可以同时在多个会话里回复；旧快照只有 `active`。
const runsOf = (snapshot?: Pick<RuntimeSnapshot, 'runs' | 'active'>): NativeRun[] => !snapshot ? [] : snapshot.runs?.length ? snapshot.runs : snapshot.active ? [snapshot.active] : [];
const liveRun = (run?: NativeRun | null) => !!run && ['starting', 'running', 'cancelling'].includes(run.status);
/// 这个会话最近一次的运行（正在进行的优先）。
const runIn = (snapshot: RuntimeSnapshot | undefined, conversationId: string | null) => { const runs = runsOf(snapshot).filter(run => run.conversation_id === conversationId); return runs.find(liveRun) || runs[runs.length - 1] || null; };
const busyIn = (snapshot: RuntimeSnapshot | undefined, conversationId: string | null) => liveRun(runIn(snapshot, conversationId));

let pendingSend: { conversationId: string; messageId: string; content: string } | null = null;
const lastFinalRuns: Record<string, string> = {};
const lastFinalSeeded = new Set<string>();
const projectChatRefreshStamp: Record<string, string> = {};
let eventSubscribed = false;
let latestDiscussion: Discussion | null = null;
const projectAgentChatDetails = new Map<string, ConversationDetail>();
const projectRoomsByGroup = new Map<string, ConversationDetail['project_agent_chats']>();
let activeProjectModule = 'team';
let expandedProjectGroup = '';
let pendingSummary: { projectId: string; enabled: boolean } | null = null;
// 项目成员专属会话里正在跑的运行（主脑派的活也跑在这里）：侧栏亮灯用。
const busyProjectChats = () => [...projectRoomsByGroup.values()].flat().filter(chat => busyIn(runtimes[baseAgent(chat.agent_id)], chat.conversation_id)).map(chat => chat.conversation_id).sort().join(',');
// 协作问答：各项目群没答的问题数（侧栏角标），当前项目群的问题列表。
const openInquiries = new Map<string, number>();
let inquiryItems: Inquiry[] = [];
let inquiryTimer = 0;
let inquiryAnsweredOpen = false;
async function refreshInquiries(groupId: string) {
  try {
    const items = await invoke<Inquiry[]>('project_inquiries', { conversationId: groupId });
    const open = items.filter(item => item.status === 'open').length;
    const changed = (openInquiries.get(groupId) || 0) !== open;
    openInquiries.set(groupId, open);
    if (changed && document.querySelector('#conversation-list')) renderList();
    if (groupId !== selectedId) return;
    const stamp = JSON.stringify(items.map(item => [item.id, item.status, item.seen, item.question]));
    const before = JSON.stringify(inquiryItems.map(item => [item.id, item.status, item.seen, item.question]));
    inquiryItems = items;
    if (stamp !== before && screen === 'chat' && detail?.project && activeProjectModule === 'inquiries') renderProjectInquiries();
  } catch { /* 读不到就保持原样 */ }
}
/// 主脑有动静时（可能挂了新问题）稍后刷新一次问答，几条事件合成一次。
function scheduleInquiryRefresh(groupId: string) {
  window.clearTimeout(inquiryTimer);
  inquiryTimer = window.setTimeout(() => void refreshInquiries(groupId), 800);
}
// 主脑派活：各项目群在外面的活数（侧栏角标），当前项目群的派活总览。
const liveBrainJobs = new Map<string, number>();
let brainOverview: BrainOverview | null = null;
let brainJobsTimer = 0;
/// 任务页哪几块（section|…）开着记到下次打开；没记过就只展开计划流程图。
const OPEN_BLOCKS = 'hub.brain-blocks';
const openJobFolds = (() => { try { return new Set<string>(JSON.parse(localStorage.getItem(OPEN_BLOCKS) ?? '["section|plan"]')); } catch { return new Set(['section|plan']); } })();
let planFilter = '';
let planPick: number | null = null;
// 流程图看的是哪份旧计划（null 看当前的）。
let planShow: number | null = null;
// 选的分类、点开的那步只属于当前项目：换了项目就清掉（步骤编号各项目各自从 1 数）。
let planFor = '';
let brainJobsPaint = '';
async function refreshBrainJobs(groupId: string) {
  try {
    // 全文（每件活的任务书和结果，几百 KB）只在派活页开着、看的就是这个项目群时才取；侧栏角标只要在做的活数。
    const page = groupId === selectedId && screen === 'chat' && !!detail?.project && activeProjectModule === 'brain-jobs';
    let live: number, overview: BrainOverview | null = null;
    if (page) { overview = await invoke<BrainOverview>('brain_overview', { conversationId: groupId }); live = overview.jobs.filter(jobLive).length; }
    else live = await invoke<number>('brain_live_jobs', { conversationId: groupId });
    const changed = (liveBrainJobs.get(groupId) || 0) !== live;
    liveBrainJobs.set(groupId, live);
    if (changed && document.querySelector('#conversation-list')) renderList();
    if (!overview || groupId !== selectedId) return;
    brainOverview = overview;
    if (screen === 'chat' && detail?.project && activeProjectModule === 'brain-jobs') renderBrainJobs();
  } catch { liveBrainJobs.set(groupId, 0); }
}
function scheduleBrainJobsRefresh(groupId: string) {
  window.clearTimeout(brainJobsTimer);
  brainJobsTimer = window.setTimeout(() => void refreshBrainJobs(groupId), 500);
}
function renderBrainJobs(force = false) {
  if (!detail?.project) return;
  const overview = brainOverview;
  const brainBusy = !!overview?.chat && busyIn(runtimes[baseAgent(overview.seat)], overview.chat);
  // 内容没变就不重绘，展开的结果和滚动位置都留着；有在做的活时用时每分钟跟着走一次。
  const stamp = JSON.stringify([overview, brainBusy, overview?.jobs.some(jobLive) ? Math.floor(Date.now() / 60000) : 0]);
  if (!force && stamp === brainJobsPaint && main.querySelector('.brain-jobs-content')) return;
  brainJobsPaint = stamp;
  const scroll = main.querySelector('.brain-jobs-content')?.scrollTop || 0;
  // 展开的计划、结果框自己也能滚，重绘后按折叠键（一条里有几个框就再按第几个）放回原处。
  const boxes = () => [...main.querySelectorAll<HTMLElement>('[data-job-fold] .brain-job-text')].map(box => {
    const fold = box.closest<HTMLElement>('[data-job-fold]')!;
    return [`${fold.dataset.jobFold}|${[...fold.querySelectorAll('.brain-job-text')].indexOf(box)}`, box] as const;
  });
  const inner = new Map(boxes().map(([key, box]) => [key, box.scrollTop]));
  if (planFor !== selectedId) { planFor = selectedId; planFilter = ''; planPick = null; planShow = null; }
  if (planShow !== null && !overview?.history.some(plan => plan.id === planShow)) { planShow = null; planFilter = ''; planPick = null; }
  main.innerHTML = brainJobsPage(detail.project.name, overview, brainBusy, escape, seat => avatar(member(seat), 'brain-job-avatar'), openJobFolds, planFilter, planPick, planShow);
  const content = main.querySelector<HTMLElement>('.brain-jobs-content');
  if (content) content.scrollTop = scroll;
  bindPlanFlow(main, `${selectedId}|${planShow ?? ''}`);
  for (const [key, box] of boxes()) box.scrollTop = inner.get(key) || 0;
  // 页面里的按钮都在这两处委托：收着的折叠框点开才补内容，补进来的按钮不用再一个个绑。
  for (const part of main.children) part.addEventListener('click', brainJobsClick as EventListener);
  // toggle 不冒泡，在捕获阶段接。
  content?.addEventListener('toggle', event => {
    const fold = event.target;
    if (!(fold instanceof HTMLDetailsElement) || !fold.dataset.jobFold) return;
    if (fold.open) { fillFold(fold); openJobFolds.add(fold.dataset.jobFold); } else openJobFolds.delete(fold.dataset.jobFold);
    if (fold.dataset.jobFold.startsWith('section|')) try { localStorage.setItem(OPEN_BLOCKS, JSON.stringify([...openJobFolds].filter(key => key.startsWith('section|')))); } catch { /* 存不下就只记到关窗口 */ }
  }, true);
  content?.addEventListener('change', event => {
    const select = (event.target as Element).closest<HTMLSelectElement>('[data-plan-show]');
    if (!select) return;
    planShow = select.value ? Number(select.value) : null;
    planFilter = ''; planPick = null;
    repaintPlan();
  });
}
/// 切分类、点步骤、换计划只重画流程图那一块：整页重画要把所有任务卡片再排一遍。
function repaintPlan() {
  const section = main.querySelector('.plan-flow-section');
  if (!section || !brainOverview) return renderBrainJobs(true);
  section.outerHTML = planSection(brainOverview, escape, planFilter, planPick, planShow, openJobFolds);
  bindPlanFlow(main, `${selectedId}|${planShow ?? ''}`);
}
function brainJobsClick(event: MouseEvent) {
  const target = event.target as Element;
  const hit = (attr: string) => target.closest<HTMLElement>(`[${attr}]`);
  // 点摘要展开之前先把内容补上，展开动画才量得到高度。
  const summary = target.closest('summary'), fold = summary?.parentElement;
  if (fold instanceof HTMLDetailsElement && fold.dataset.jobFold && !fold.open) fillFold(fold);
  // 比一屏还长的块（如「已结束」）收起时不播动画：高度逐帧缩，滚动位置跟着被逐帧拽，整页一顿一顿往下掉。
  else if (fold instanceof HTMLDetailsElement && fold.dataset.jobFold && fold.offsetHeight > main.clientHeight) { event.preventDefault(); openInstantly(fold, false); }
  let el: HTMLElement | null;
  if (hit('data-project-return-team')) void selectProjectModule(selectedId, 'team');
  else if ((el = hit('data-open-seat'))) void selectProjectModule(selectedId, el.dataset.openSeat!);
  else if ((el = hit('data-plan-filter'))) {
    planFilter = planFilter === el.dataset.planFilter ? '' : el.dataset.planFilter!;
    repaintPlan();
  } else if ((el = hit('data-plan-pick'))) {
    const id = Number(el.dataset.planPick);
    planPick = planPick === id ? null : id;
    repaintPlan();
    revealPlanNode(main, id, planPick === id);
  } else if ((el = hit('data-show-job'))) {
    // 从流程图跳到那件活：收在「已结束的任务」里的先一层层展开，滚过去闪一下。
    const id = CSS.escape(el.dataset.showJob!), at = (key: string) => main.querySelector<HTMLDetailsElement>(`details[data-job-fold="${key}"]`);
    const show = (fold: HTMLDetailsElement | null) => { if (fold && !fold.open) { fillFold(fold); openInstantly(fold, true); } };
    let card = main.querySelector<HTMLElement>(`.brain-job[data-job-id="${id}"]`);
    if (!card) {
      show(at('section|ended'));
      if (!at(`job|${id}`)?.checkVisibility()) show(at('jobs|rest'));
      show(at(`job|${id}`));
      card = at(`job|${id}`);
    }
    if (!card) return;
    // 展开的一件比一屏还长，对准标题行，不对准正中。
    (card instanceof HTMLDetailsElement ? card.firstElementChild! : card).scrollIntoView({ behavior: 'smooth', block: 'center' });
    card.classList.remove('flash'); void card.offsetWidth; card.classList.add('flash');
  } else if ((el = hit('data-stop-job'))) void stopBrainJob(el as HTMLButtonElement);
  else if ((el = hit('data-watch-action'))) void watchAction(el as HTMLButtonElement);
  else if ((el = hit('data-cancel-request'))) void cancelRequest(el as HTMLButtonElement);
  else if ((el = hit('data-remove'))) void removeItems(el as HTMLButtonElement);
}
/// 删除待机、任务书、项目往来，停掉项目往来，都要点两下：主脑挂的东西删了就没了。
function armed(button: HTMLButtonElement, prompt: string) {
  if (button.dataset.armed) return true;
  button.dataset.armed = '1'; button.textContent = prompt; button.classList.add('danger');
  return false;
}
const WATCH_DONE: Record<string, string> = { pause: '已暂停', resume: '已恢复', run: '马上跑一次', remove: '已删除' };
async function watchAction(button: HTMLButtonElement) {
  const action = button.dataset.watchAction!;
  if (action === 'remove' && !armed(button, '确认删除？')) return;
  button.disabled = true;
  try {
    await invoke('brain_watch_action', { conversationId: selectedId, watchId: button.dataset.watchId, action });
    toast(WATCH_DONE[action]);
  } catch (error) { toast(errorText(error), true); button.disabled = false; }
  await refreshBrainJobs(selectedId);
}
async function cancelRequest(button: HTMLButtonElement) {
  if (!armed(button, '确认停掉？')) return;
  button.disabled = true;
  try {
    await invoke('cancel_project_request', { conversationId: selectedId, requestId: button.dataset.cancelRequest });
    toast(`已停掉，两边的${ld(1, 1)}都会收到说明`);
  } catch (error) { toast(errorText(error), true); button.disabled = false; }
  await refreshBrainJobs(selectedId);
}
/// 删任务书、旧计划、做完的任务、结束了的待机和项目往来；按钮上带着删哪一种、哪几份。
async function removeItems(button: HTMLButtonElement) {
  if (!armed(button, button.dataset.confirm!)) return;
  button.disabled = true;
  const kind = button.dataset.remove!;
  try {
    await invoke('remove_brain_items', { conversationId: selectedId, kind, ids: JSON.parse(button.dataset.ids!) });
    toast(kind === 'docs' ? '已删除，原文件挪到项目的 .tongxi/已删除/' : '已删除');
  } catch (error) { toast(errorText(error), true); button.disabled = false; }
  await refreshBrainJobs(selectedId);
}
async function stopBrainJob(button: HTMLButtonElement) {
  // 点两下才停：成员做到一半的活停了就没了。
  if (!button.dataset.armed) { button.dataset.armed = '1'; button.textContent = '确认停止？'; button.classList.add('danger'); return; }
  button.disabled = true;
  try {
    await invoke('stop_brain_job', { conversationId: selectedId, jobId: button.dataset.stopJob });
    toast(`已停下，${ld(0, 1)}会收到说明`);
  } catch (error) { toast(errorText(error), true); button.disabled = false; }
  await refreshBrainJobs(selectedId);
}
// 计划和任务书是主脑直接写的文件，没有事件通知：开着派活页时隔几秒重读一次（没变不重绘），用时也跟着走。
setInterval(() => { if (screen === 'chat' && detail?.project && activeProjectModule === 'brain-jobs') void refreshBrainJobs(selectedId); }, 10000);

function renderProjectInquiries() {
  if (!detail?.project) return;
  const draft = new Map([...main.querySelectorAll<HTMLFormElement>('[data-inquiry-form]')].map(form => [form.dataset.inquiryForm!, form.querySelector('textarea')!.value]));
  main.innerHTML = inquiryPage(detail.project.name, inquiryItems, escape, id => member(id).name);
  main.querySelector('[data-project-return-team]')?.addEventListener('click', () => void selectProjectModule(selectedId, 'team'));
  const answered = main.querySelector<HTMLDetailsElement>('.inquiry-answered');
  if (answered) { answered.open = inquiryAnsweredOpen; answered.addEventListener('toggle', () => { inquiryAnsweredOpen = answered.open; }); }
  main.querySelectorAll<HTMLFormElement>('[data-inquiry-form]').forEach(form => {
    const id = form.dataset.inquiryForm!;
    const box = form.querySelector('textarea')!;
    box.value = draft.get(id) || '';
    form.closest('.inquiry-card')?.querySelectorAll<HTMLButtonElement>('[data-inquiry-option]').forEach(button => button.addEventListener('click', () => { box.value = button.dataset.inquiryOption || ''; box.focus(); }));
    mountAnswerFiles(box, selectedId, message => toast(message, true));
    const submit = async (answer: string) => {
      if (!answer) return;
      form.querySelectorAll('button').forEach(button => { button.disabled = true; });
      try {
        await invoke('answer_project_inquiry', { conversationId: selectedId, inquiryId: id, answer });
        box.value = '';
        toast(answer === IGNORED_ANSWER ? `已忽略，${ld(0, 1)}会按自己的判断处理` : `已回答，${ld(0, 1)}会收到你的回答`);
      } catch (error) {
        toast(errorText(error), true);
        form.querySelectorAll('button').forEach(button => { button.disabled = false; });
      }
      await refreshInquiries(selectedId);
    };
    form.querySelector('[data-inquiry-ignore]')!.addEventListener('click', () => void submit(IGNORED_ANSWER));
    form.addEventListener('submit', event => { event.preventDefault(); void submit(box.value.trim()); });
  });
}

let discussionRevision = 0;
let groupConnecting = false;
let pendingDiscussion: { conversationId: string; messageId: string; content: string; participants: string[]; rounds: number } | null = null;
const discussionBusy = (job: Discussion | null | undefined) => !!job && ['running', 'cancelling'].includes(job.status);
const currentDiscussion = () => latestDiscussion?.conversation_id === selectedId ? latestDiscussion : detail?.discussions[0] || null;
function groupOptions() {
  const room = detail!.conversation;
  let stored: { participants?: string[]; rounds?: number } = {};
  try { const parsed = JSON.parse(localStorage.getItem(`hub.discussion.${room.id}`) || '{}'); if (parsed && typeof parsed === 'object') stored = parsed; } catch { /* use defaults */ }
  return { participants: Array.isArray(stored.participants) ? room.members.filter(id => stored.participants!.includes(id)) : room.members.filter(id => id !== 'albion-wsl'), rounds: [1, 2, 3].includes(stored.rounds || 0) ? stored.rounds! : 1 };
}
function adoptDiscussion(job: Discussion) {
  if (latestDiscussion?.id === job.id && (job.updated_at < latestDiscussion.updated_at || job.turns.length < latestDiscussion.turns.length || (!discussionBusy(latestDiscussion) && discussionBusy(job)) || (latestDiscussion.status === 'cancelling' && job.status === 'running'))) return;
  if (latestDiscussion && job.id !== latestDiscussion.id && job.created_at < latestDiscussion.created_at) return;
  latestDiscussion = job;
  if (detail?.conversation.id === job.conversation_id) {
    detail.discussions = [job, ...detail.discussions.filter(item => item.id !== job.id)];
  }
  updateRuntimeControls();
}
const runBusy = () => busyIn(currentRuntime(), selectedId);
const nativeChat = () => detail?.conversation.kind === 'direct' && ['codex-win', 'hermes-win', 'dsh-win', 'claude-win', 'opencode-win', 'antigravity-win', 'albion-wsl'].includes(currentAgentId());
const connectionLabel = () => currentRuntime().connection === 'connected' ? '接口已连接' : currentRuntime().connection === 'connecting' ? '正在连接' : '未连接';
const pullRuntime: Record<string, () => void> = {};
function adoptRuntime(snapshot: RuntimeSnapshot, agentId = currentAgentId()) {
  const old = runtimes[agentId];
  if (old && snapshot.revision < old.revision) return false;
  const before = busyProjectChats();
  runtimes[agentId] = snapshot;
  // 侧栏的成员活动灯只在重绘列表时更新：谁忙谁闲变了就重绘，不然灯会停在旧状态。
  if (busyProjectChats() !== before && document.querySelector('#conversation-list')) {
    renderList();
    if (screen === 'chat' && detail?.project && activeProjectModule === 'brain-jobs') renderBrainJobs();
  }
  return true;
}

app.innerHTML = `
  ${backdropHtml}
  <div class="shell">
    <aside class="sidebar">
      <div class="brand" id="window-drag-region" title="拖动窗口，双击最大化"><strong>同席</strong><button type="button" class="version" id="app-version" title="检查更新">…</button><button id="new-conversation" class="icon-button filled" aria-label="新建会话" title="新建会话">${icon('plus')}</button></div>
      <label class="search">${icon('search')}<input id="search" placeholder="搜索会话或消息" aria-label="搜索会话或消息" maxlength="120"><kbd>Ctrl K</kbd></label>
      <div class="filters" aria-label="会话类型"><button data-filter="all" class="selected">全部</button><button data-filter="direct">私聊</button><button data-filter="group">群聊</button><button id="archive-filter" title="查看归档">${icon('archive')}<span>归档</span></button></div>
      <div id="conversation-list" class="conversation-list" aria-label="会话列表"></div>
      <div class="sidebar-bottom"><div class="sidebar-actions"><button id="service-link">${icon('settings')}<span>成员与服务</span><span class="count-pill" id="member-count">${agents.length}</span></button><button id="theme-link" class="icon-button" aria-label="主题背景" title="主题背景">${icon('palette')}</button></div></div>
    </aside>
    <main id="main" class="main"><div class="loading wait-pill">正在打开你的工作空间…</div></main>
  </div>
  <button type="button" id="mobile-back" class="icon-button mobile-back" aria-label="返回会话列表" title="返回会话列表">${icon('back')}</button>
  <div class="window-controls" aria-label="窗口操作"><button id="hud-toggle" aria-label="HUD 模式" title="HUD 模式">▣</button><button id="window-minimize" aria-label="最小化到托盘" title="最小化到托盘">−</button><button id="window-maximize" aria-label="最大化" title="最大化">□</button><button id="window-close" aria-label="退出同席" title="退出同席">×</button></div>
  ${(['North', 'South', 'East', 'West', 'NorthEast', 'NorthWest', 'SouthEast', 'SouthWest'] as const).map(direction => `<div class="resize-edge resize-${direction}" data-resize="${direction}" aria-hidden="true"></div>`).join('')}
  <div id="toast" class="toast" role="status" aria-live="polite"></div>
  <dialog id="modal" class="modal"></dialog>
`;

void applyTheme(undefined, false);
const main = document.querySelector<HTMLDivElement>('#main')!;
document.querySelector('#theme-link')!.addEventListener('click', () => void themePicker({ escape, open: openModal, modal, toast }).catch(error => toast(errorText(error), true)));
/// 摘要胶囊：点一下展开对应的浮层，再点、点外面或按 Esc 收起。设置改动后摘要跟着变。
function wireToolChips() {
  const tools = main.querySelector<HTMLElement>('#chat-tools');
  if (!tools) return;
  const close = () => tools.querySelectorAll<HTMLElement>('.tool-pop.open').forEach(pop => { pop.classList.remove('open'); tools.querySelector(`[data-tool-toggle="${pop.id}"]`)?.setAttribute('aria-expanded', 'false'); });
  tools.querySelectorAll<HTMLButtonElement>('[data-tool-toggle]').forEach(chip => chip.addEventListener('click', () => {
    const pop = tools.querySelector<HTMLElement>(`#${chip.dataset.toolToggle}`)!;
    const opening = !pop.classList.contains('open');
    close();
    if (opening) { pop.classList.add('open'); chip.setAttribute('aria-expanded', 'true'); }
  }));
  tools.addEventListener('change', () => setTimeout(paintToolChips, 0));
  const outside = (event: Event) => {
    if (!tools.isConnected) { document.removeEventListener('pointerdown', outside, true); document.removeEventListener('keydown', escape_, true); return; }
    if (!tools.contains(event.target as Node)) close();
  };
  const escape_ = (event: KeyboardEvent) => { if (event.key === 'Escape' && tools.querySelector('.tool-pop.open')) { close(); event.stopPropagation(); } };
  document.addEventListener('pointerdown', outside, true);
  document.addEventListener('keydown', escape_, true);
  paintToolChips();
}

/// 换会话、换页面时旧页面化雾淡出、新页面从雾里清晰；同一页面里的重绘不再播放，免得刷新时闪。
let enterTimer: ReturnType<typeof setTimeout>;
function enterView(view: string) {
  if (main.dataset.view === view) return;
  main.dataset.view = view;
  document.querySelector('#service-link')?.classList.toggle('active', view === 'services');
  fogOut(main);
  main.classList.remove('view-enter'); void main.offsetWidth; main.classList.add('view-enter');
  clearTimeout(enterTimer); enterTimer = setTimeout(() => main.classList.remove('view-enter'), 520);
}
let membersOpen = false;
/// 手机（≤600px）一次只显示一页：会话列表或会话页；窄屏样式见 mobile.css，桌面宽度下这个属性无效。
// 手机上会话页时侧栏是 display:none：重绘它白花 50ms 左右（还会强制整页排版），先记下「过期了」，回到列表页再补。
let listStale = false;
const setMobileView = (view: 'list' | 'chat') => { document.documentElement.dataset.mview = view; if (view === 'list' && listStale) { listStale = false; renderList(); } };
setMobileView('list');
if (isRemote) document.documentElement.dataset.remote = '1';
new MutationObserver(()=>hydrateAttachments(main)).observe(main,{childList:true,subtree:true});
watchArrivals(main, () => main.dataset.view);
let pendingQuestions:PendingChatQuestion[]=[];
const noticedQuestions=new Set<string>();
main.addEventListener('focusout', () => { setTimeout(() => renderLiveSettings(), 0); });
const modal = document.querySelector<HTMLDialogElement>('#modal')!;
// 点弹窗外面的遮罩就关掉；在框里按下、拖到外面松开（比如选字）不算。
{
  const outside = (event: MouseEvent) => {
    if (event.target !== modal) return false;
    const box = modal.getBoundingClientRect();
    return event.clientX < box.left || event.clientX > box.right || event.clientY < box.top || event.clientY > box.bottom;
  };
  let pressedOutside = false;
  modal.addEventListener('pointerdown', event => { pressedOutside = outside(event); });
  modal.addEventListener('click', event => { if (pressedOutside && outside(event)) modal.close(); pressedOutside = false; });
}
installMessageMenu(main, () => selectedId, async target => {
  try {
    await invoke('remove_conversation_item', { conversationId: target.conversationId, kind: target.kind, id: target.id });
    projectAgentChatDetails.delete(target.conversationId);
    await refreshList();
    if (selectedId) await selectConversation(selectedId);
    toast('本机记录已删除');
  } catch (error) { toast(errorText(error), true); }
});

if (isTauri()) {
  const window = getCurrentWindow();
  // HUD 视图 = 同一个前端 + 一条紧凑皮肤。身份靠 `?win=hud`（查询串在 # 之前，参考 Hermes 的
  // hud-url 契约：放进 hash 会被前端路由吃掉），窗口 label 作为兜底。
  if (new URLSearchParams(location.search).get('win') === 'hud' || window.label === 'hud') {
    document.documentElement.dataset.hud = '1';
    document.querySelector('#splash')?.remove(); // HUD 是透明小窗，不要整屏加载页
    // HUD 有独立的 WebView2 数据目录，读不到主窗口的「当前会话」，靠事件同步。
    void listen<{ id: string }>('hud:select', event => { if (event.payload?.id) void selectConversation(event.payload.id); });
    void emit('hud:ready');
    // 窗口创建时先不显示（参考 Hermes 的 show:false + reveal）：皮肤套上之后再露脸，避免白闪。
    // 建窗时的 skip_taskbar 只对可见窗口生效：隐藏状态建出来、这里再显示，任务栏就又冒出来，所以显示后再设一次。
    void window.show().then(() => window.setSkipTaskbar(true));
    // 「光标在输入框里」才亮起正文画布（Hermes 的 data-hud-typing 同理）。要查询 :focus 而不是
    // 读 activeElement——切到别的 App 时窗口失焦但 activeElement 不动，查询才不会把画布一直点亮。
    const applyTyping = () => document.documentElement.toggleAttribute('data-hud-typing', !!(document.querySelector('#message-input:focus,[data-project-agent-chat-input]:focus') || (modal.open && modal.contains(document.activeElement))));
    applyTyping();
    document.addEventListener('focusin', applyTyping);
    document.addEventListener('focusout', applyTyping);
    // 注意：这里的 `window` 是 Tauri 的窗口对象，DOM 的焦点事件得走 globalThis。
    // 浮窗被拉大/缩小时把最新一条重新贴到底：尺寸变了布局就变了，不然最后一行会飘到视窗外。
    void window.onResized(() => {
      if (document.documentElement.dataset.hud !== '1') return;
      pinToBottom(document.querySelector('.messages'));
    });
    globalThis.addEventListener('focus', applyTyping);
    globalThis.addEventListener('blur', () => requestAnimationFrame(applyTyping));
  }
  // 两个窗口的输入框都随内容长高（主窗口最多 200px、HUD 里 96px），和 Hermes 的输入栏一样。
  // 原来这条只挂在 HUD 分支里，主窗口固定三行看不出来；输入框改成一行起就必须两个窗口都挂。
  document.addEventListener('input', event => {
    const input = event.target as HTMLTextAreaElement | null;
    if (!(input?.id === 'message-input' || input?.matches('[data-project-agent-chat-input]'))) return;
    resizeComposer(input);
  });
  const action = (work: () => Promise<unknown>) => void work().catch(error => toast(errorText(error), true));
  document.querySelector('#window-minimize')!.addEventListener('click', () => action(() => window.minimize()));
  document.querySelector('#window-maximize')!.addEventListener('click', () => action(() => window.toggleMaximize()));
  document.querySelector('#window-close')!.addEventListener('click', () => action(() => window.close()));
  const hudButton = document.querySelector<HTMLButtonElement>('#hud-toggle')!;
  if (document.documentElement.dataset.hud === '1') {
    hudButton.hidden = true;
    // 退出按钮嵌在输入栏里，跟着会话一起重渲染，所以走委托。
    document.addEventListener('click', event => {
      if (!(event.target as Element | null)?.closest('[data-hud-exit]')) return;
      void action(async () => { await invoke<boolean>('set_hud_enabled', { enabled: false }); });
    });
  }
  else hudButton.addEventListener('click', () => action(async () => {
    const open = await invoke<boolean>('set_hud_enabled', { enabled: !hudButton.classList.contains('active') });
    hudButton.classList.toggle('active', open);
    hudActive = open;
    if (open && selectedId) void emit('hud:select', { id: selectedId });
  }));
  void listen('hud:ready', () => { if (hudActive && selectedId) void emit('hud:select', { id: selectedId }); });
  // HUD 也可能从它自己那边、托盘或快捷键关掉；以广播为准，按钮不能和真实状态不一致。
  void listen<boolean>('hud:active', event => {
    const open = event.payload === true;
    hudActive = open;
    hudButton.classList.toggle('active', open);
  });
  const directions = ['North', 'South', 'East', 'West', 'NorthEast', 'NorthWest', 'SouthEast', 'SouthWest'] as const;
  // 屏幕坐标 → 绝对 bounds：保持对边不动，宽高夹到 HUD 的最小尺寸（与建窗的 min_inner_size 一致）。
  const hudResizeBounds = (origin: { x: number; y: number; width: number; height: number }, direction: string, dx: number, dy: number) => {
    const west = direction.includes('West');
    const east = direction.includes('East');
    const north = direction.includes('North');
    const south = direction.includes('South');
    const width = west ? Math.max(380, origin.width - dx) : east ? Math.max(380, origin.width + dx) : origin.width;
    const height = north ? Math.max(160, origin.height - dy) : south ? Math.max(160, origin.height + dy) : origin.height;
    return { x: west ? origin.x + origin.width - width : origin.x, y: north ? origin.y + origin.height - height : origin.y, width, height };
  };
  for (const direction of directions) {
    document.querySelector(`[data-resize="${direction}"]`)!.addEventListener('mousedown', event => {
      if ((event as MouseEvent).button !== 0 || modal.open) return;
      event.preventDefault();
      if (document.documentElement.dataset.hud !== '1') {
        action(() => window.startResizeDragging(direction));
        return;
      }
      // HUD 平时不可缩放（透明无边框 + resizable 会给系统留边缘热区，一拖就把窗口拖长），
      // 所以缩放只能程序化做：这里用指针的屏幕坐标算绝对 bounds，交给 set_hud_bounds
      // （它只在尺寸真的变了那一下临时开一下 resizable）。用屏幕坐标而不是 client 坐标——
      // 窗口在拖的过程中位置和尺寸同时在变，client 坐标不可信。
      // 注意本文件里 `window` 被 getCurrentWindow() 遮住了，DOM 的根要显式取。
      const root = globalThis as unknown as Window & typeof globalThis;
      const origin = { x: root.screenX, y: root.screenY, width: root.outerWidth, height: root.outerHeight };
      const start = { x: (event as MouseEvent).screenX, y: (event as MouseEvent).screenY };
      const move = (moveEvent: MouseEvent) => {
        const bounds = hudResizeBounds(origin, direction, moveEvent.screenX - start.x, moveEvent.screenY - start.y);
        void invoke('set_hud_bounds', bounds).catch(() => {});
      };
      const done = () => {
        root.removeEventListener('mousemove', move, true);
        root.removeEventListener('mouseup', done, true);
      };
      root.addEventListener('mousemove', move, true);
      root.addEventListener('mouseup', done, true);
    });
  }
  app.addEventListener('mousedown', event => {
    const target = event.target as Element;
    if (event.button !== 0 || modal.open || target.closest('button, input, textarea, select, a, label, .avatar-picker')) return;
    if (target.closest('#window-drag-region, .chat-header, [data-hud-grip], html[data-hud] .composer, html[data-hud] .project-agent-chat-composer')) {
      event.preventDefault();
      action(() => event.detail === 2 ? window.toggleMaximize() : window.startDragging());
    }
  });
  const updateWindowControl = async () => {
    const maximized = await window.isMaximized();
    document.body.classList.toggle('maximized', maximized);
    const button = document.querySelector<HTMLButtonElement>('#window-maximize')!;
    button.textContent = maximized ? '❐' : '□';
    button.title = maximized ? '还原窗口' : '最大化';
    button.setAttribute('aria-label', button.title);
  };
  void window.onResized(() => void updateWindowControl().catch(() => {}));
  void updateWindowControl().catch(() => {});
}

function toast(text: string, error = false) {
  const element = document.querySelector<HTMLDivElement>('#toast')!;
  clearTimeout(toastTimer);
  element.textContent = relabel(text);
  element.className = `toast visible ${error ? 'error' : ''}`;
  toastTimer = setTimeout(() => element.classList.remove('visible'), 4200);
}

function errorText(error: unknown) { return typeof error === 'string' ? error : error instanceof Error ? error.message : '操作未完成，请重试'; }
// agents 要等 boot 里那次 list_agents 回来才有；在这之前事件回调（runtime state）也会
// 走到这里，取不到成员就用 id 兜底——不能让它抛 "reading 'name'"，那会在 HUD 打开时弹错。
/// 成员名分两级：globalMember 是成员本身（「成员与服务」里的名字）；member 在项目群里优先用
/// 本项目给这个会话起的名字（后端算好的 name，含多会话编号），其他地方等同 globalMember。
function member(id: string): Agent {
  const chat = detail?.project ? detail.project_agent_chats?.find(item => item.agent_id === id) : null;
  const global = globalMember(id);
  return chat?.name ? { ...global, name: chat.name } : global;
}
function globalMember(id: string): Agent {
  const owner = isSeat(id) ? agents.find(agent => agent.id === baseAgent(id)) : null;
  if (owner) return { ...owner, id, name: isBrain(id) ? ld() : `${owner.name} ${seatSlot(id)}号` };
  return agents.find(agent => agent.id === id) || { id, name: id, subtitle: '', role: '', location: '', accent: '', status: 'not_connected' };
}
function time(timestamp: number) { return new Intl.DateTimeFormat('zh-CN', { hour: '2-digit', minute: '2-digit' }).format(timestamp); }
/** 会话列表里的时间：今天写时刻，昨天写「昨天」，一周内写星期，再早写月/日，隔了大半年写年/月（同 desktop-gpui 的 data::list_time）。 */
function listTime(timestamp: number) {
  const then = new Date(timestamp), day = (value: Date) => Date.UTC(value.getFullYear(), value.getMonth(), value.getDate());
  const days = (day(new Date()) - day(then)) / 864e5;
  if (days <= 0) return time(timestamp);
  if (days === 1) return '昨天';
  if (days < 7) return `周${'日一二三四五六'[then.getDay()]}`;
  return days <= 270 ? `${then.getMonth() + 1}/${then.getDate()}` : `${then.getFullYear()}/${then.getMonth() + 1}`;
}
function date(timestamp: number) { return new Intl.DateTimeFormat('zh-CN', { month: 'short', day: 'numeric' }).format(timestamp); }
function draftKey(id: string) { return `hub.draft.${id}`; }
function readDraft(id: string) { return localStorage.getItem(draftKey(id)) || ''; }

function renderList() {
  // 侧栏卡片正在就地改名时先不重绘，免得把输入框冲掉；结束后补一次。
  if (renamingConversation) { listRenderPending = true; return; }
  if (document.documentElement.dataset.mview === 'chat' && matchMedia('(max-width: 600px)').matches) { listStale = true; return; }
  document.querySelectorAll<HTMLButtonElement>('[data-filter]').forEach(button => button.classList.toggle('selected', button.dataset.filter === filter));
  const archiveButton = document.querySelector<HTMLButtonElement>('#archive-filter')!;
  archiveButton.classList.toggle('selected', archived);
  archiveButton.title = archived ? '返回最近会话' : '查看归档';
  const visible = conversations.filter(conversation => filter === 'all' || conversation.kind === filter);
  const list = document.querySelector<HTMLDivElement>('#conversation-list')!;
  const before = measure(list);
  const next = document.createElement('template');
  next.innerHTML = visible.length ? visible.map(conversation => {
    const agent = conversation.kind === 'direct' ? globalMember(conversation.members[0]) : null;
    const rooms = conversation.kind === 'group' ? projectRoomsByGroup.get(conversation.id) || [] : [];
    const expanded = conversation.id === expandedProjectGroup && rooms.length > 0;
    const active = screen === 'chat' && conversation.id === selectedId;
    const row = `<button class="conversation ${active ? 'active' : ''}" data-conversation="${escape(conversation.id)}">
      ${agent ? avatar(agent) : groupFace(conversation.id, '', conversation.members)}
      <span class="conversation-text"><span class="conversation-title">${escape(conversation.title)}</span><span class="conversation-preview">${escape(relabel(attachmentText(visibleQuestionReply(conversation.preview,true)).replace(/\*\*|`/g, '').trim()) || (conversation.kind === 'group' ? `${conversation.members.length} 位成员 · 新的讨论` : agent!.subtitle))}</span></span>
<span class="conversation-meta">${pendingQuestions.some(q=>q.conversation_id===conversation.id||q.group_id===conversation.id)?'<span class="question-sidebar-badge">待回答</span>':!expanded&&openInquiries.get(conversation.id)?`<span class="question-sidebar-badge" title="协作问答里有 ${openInquiries.get(conversation.id)} 个问题待你确认">${openInquiries.get(conversation.id)} 问</span>`:''}${conversation.message_count || conversation.preview ? `<span>${listTime(conversation.updated_at)}</span>` : ''}</span>
    </button>`;
    if (!rooms.length) return `<div class="conversation-item" data-order-id="${escape(conversation.id)}">${row}</div>`;
    const children = `<button class="project-module-row ${active && activeProjectModule === 'team' ? 'active' : ''}" data-project-module="team" data-group-id="${escape(conversation.id)}"><span class="project-module-icon">☷</span><span>团队对话</span></button><button class="project-module-row ${active && activeProjectModule === 'inquiries' ? 'active' : ''}" data-project-module="inquiries" data-group-id="${escape(conversation.id)}"><span class="project-module-icon">?</span><span>协作问答</span>${openInquiries.get(conversation.id) ? `<span class="question-sidebar-badge" title="${openInquiries.get(conversation.id)} 个问题待你确认">${openInquiries.get(conversation.id)}</span>` : ''}</button><button class="project-module-row ${active && activeProjectModule === 'brain-jobs' ? 'active' : ''}" data-project-module="brain-jobs" data-group-id="${escape(conversation.id)}"><span class="project-module-icon">⇄</span><span>${ld(0, 1)}任务</span>${liveBrainJobs.get(conversation.id) ? `<span class="brain-jobs-badge" title="${liveBrainJobs.get(conversation.id)} 项任务进行中">${liveBrainJobs.get(conversation.id)} 进行中</span>` : ''}</button>${rooms.map(chat => `<button class="project-module-row ${active && activeProjectModule === chat.agent_id ? 'active' : ''}" data-project-module="${escape(chat.agent_id)}" data-group-id="${escape(conversation.id)}">${avatar(member(chat.agent_id), 'project-module-avatar')}<span>${escape(chat.name || globalMember(chat.agent_id).name)}</span>${pendingQuestions.some(q=>q.group_id===conversation.id&&q.agent_id===chat.agent_id)?'<span class="question-sidebar-badge">待答</span>':busyIn(runtimes[baseAgent(chat.agent_id)], chat.conversation_id) ? '<i class="project-active-dot"></i>' : ''}</button>`).join('')}`;
    // 展开钮在卡片外面（按钮不能套按钮）：点卡片只选中，点它才展开、收起子栏。
    const toggle = `<button class="project-expand" data-project-expand="${escape(conversation.id)}" aria-expanded="${expanded}" aria-controls="project-subnav-${escape(conversation.id)}" aria-label="${expanded ? '收起' : '展开'}${escape(conversation.title)}" title="${expanded ? '收起' : '展开'}"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3.5 10.5 8 6 12.5"/></svg></button>`;
    return `<div class="conversation-item conversation-branch ${expanded ? 'expanded' : ''}" data-order-id="${escape(conversation.id)}"><div class="conversation-branch-row">${row}${toggle}</div><div class="project-subnav" id="project-subnav-${escape(conversation.id)}" ${expanded ? '' : 'hidden'}>${children}</div></div>`;
  }).join('') : `<div class="list-empty">${archived ? '没有归档的会话' : '这里还没有会话'}</div>`;
  // 就地合并而不是整列重建：切会话时没变的卡片、头像、展开的子栏原样留着，不会整列闪一下。
  morphChildren(list, next.content, '.nav-glider');
  // 卡片会被就地复用，点击用委托、只绑一次。
  if (!list.dataset.clickBound) {
    list.dataset.clickBound = '1';
    list.addEventListener('click', event => {
      const target = event.target as HTMLElement;
      const module = target.closest<HTMLButtonElement>('[data-project-module]');
      if (module) { setMobileView('chat'); void selectProjectModule(module.dataset.groupId || '', module.dataset.projectModule || 'team'); return; }
      const toggle = target.closest<HTMLButtonElement>('[data-project-expand]')?.dataset.projectExpand;
      if (toggle !== undefined) { expandedProjectGroup = expandedProjectGroup === toggle ? '' : toggle; renderList(); return; }
      const id = target.closest<HTMLButtonElement>('[data-conversation]')?.dataset.conversation;
      if (id) {
        // 手机上项目群卡片只负责展开/收起子栏（团队对话是子栏第一行），不然进了团队对话就够不到协作问答、主脑任务。
        const narrow = narrowScreen();
        if (narrow && target.closest('.conversation-branch')) { expandedProjectGroup = expandedProjectGroup === id ? '' : id; renderList(); return; }
        // 刚启动还没打开过的项目群不知道有没有成员房间：先问一次再决定展开还是进会话。
        if (narrow && conversations.find(conversation => conversation.id === id)?.kind === 'group' && !projectRoomsByGroup.has(id)) { void expandUnknownGroup(id, target.closest('.conversation')); return; }
        setMobileView('chat'); void selectConversation(id);
      }
    });
  }
  bindConversationDrag(list, visible.map(conversation => conversation.id));
  glide(list, before);
}

async function expandUnknownGroup(id: string, card: Element | null) {
  card?.classList.add('loading');
  try {
    const rooms = (await invoke<ConversationDetail>('get_conversation', { id })).project_agent_chats || [];
    projectRoomsByGroup.set(id, rooms);
    if (rooms.length) { expandedProjectGroup = id; renderList(); return; }
  } catch (error) { toast(errorText(error), true); }
  card?.classList.remove('loading');
  setMobileView('chat'); void selectConversation(id);
}

/// 就地改名：把标题元素换成输入框，Enter 或失焦保存，Esc 取消。侧栏卡片右键与聊天页标题双击共用。
let renamingConversation: string | null = null;
let listRenderPending = false;
function startInlineRename(id: string, title: HTMLElement) {
  const conversation = conversations.find(item => item.id === id) || (detail?.conversation.id === id ? detail.conversation : null);
  if (!conversation || renamingConversation) return;
  renamingConversation = id;
  const original = conversation.title;
  const input = document.createElement('input');
  input.className = 'inline-rename';
  input.maxLength = 80;
  input.value = original;
  input.setAttribute('aria-label', '会话名称');
  title.replaceChildren(input);
  // 输入框可能在侧栏的按钮里：点击、按下不能冒泡成“打开会话”或“开始拖动”。
  for (const type of ['click', 'pointerdown', 'dblclick', 'contextmenu'] as const) input.addEventListener(type, event => event.stopPropagation());
  let done = false;
  const finish = async (save: boolean) => {
    if (done) return;
    done = true;
    const value = input.value.trim();
    renamingConversation = null;
    title.textContent = original;
    if (save && value && value !== original) {
      try {
        const updated = await invoke<Conversation>('rename_conversation', { id, title: value });
        title.textContent = updated.title;
        if (detail?.conversation.id === id) {
          detail.conversation.title = updated.title;
          const heading = document.querySelector<HTMLElement>('.chat-heading h1');
          if (heading) heading.textContent = updated.title;
        }
        toast('会话名称已更新');
        await refreshList();
        return;
      } catch (error) { toast(errorText(error), true); }
    }
    if (listRenderPending) { listRenderPending = false; renderList(); }
  };
  input.addEventListener('keydown', event => {
    event.stopPropagation();
    if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); void finish(true); }
    else if (event.key === 'Escape') { event.preventDefault(); void finish(false); }
  });
  input.addEventListener('blur', () => void finish(true));
  input.focus();
  input.select();
}

/// 侧栏卡片右键菜单：重命名、归档/恢复、删除，样式沿用消息右键菜单。
function installConversationMenu(list: HTMLElement) {
  let menu: HTMLElement | null = null;
  const close = () => { menu?.remove(); menu = null; };
  list.addEventListener('contextmenu', event => {
    const row = (event.target as Element).closest<HTMLElement>('[data-conversation]');
    if (!row) return;
    event.preventDefault(); close();
    const id = row.dataset.conversation!;
    menu = document.createElement('div');
    menu.className = 'message-context-menu conversation-context-menu'; menu.setAttribute('role', 'menu');
    const conversation = conversations.find(item => item.id === id);
    menu.innerHTML = `<button type="button" role="menuitem" data-conversation-rename>重命名</button>`
      + (conversation ? `<button type="button" role="menuitem" data-conversation-archive>${conversation.archived ? '恢复会话' : '归档'}</button><button type="button" role="menuitem" class="danger" data-conversation-delete>删除</button>` : '');
    document.body.append(menu);
    menu.style.left = `${Math.min(event.clientX, innerWidth - menu.offsetWidth - 12)}px`;
    menu.style.top = `${Math.min(event.clientY, innerHeight - menu.offsetHeight - 12)}px`;
    const button = menu.querySelector<HTMLButtonElement>('[data-conversation-rename]')!;
    button.focus();
    button.addEventListener('click', () => {
      close();
      const title = list.querySelector<HTMLElement>(`[data-conversation="${CSS.escape(id)}"] .conversation-title`);
      if (title) startInlineRename(id, title);
    });
    menu.querySelector('[data-conversation-archive]')?.addEventListener('click', () => { close(); if (conversation) void toggleArchive(conversation); });
    menu.querySelector('[data-conversation-delete]')?.addEventListener('click', () => { close(); if (conversation) confirmDeleteConversation(conversation); });
  });
  document.addEventListener('pointerdown', event => { if (!menu?.contains(event.target as Node)) close(); });
  document.addEventListener('keydown', event => { if (event.key === 'Escape') close(); });
  window.addEventListener('blur', close);
}

/// 侧栏会话卡片拖动排序：按住移动超过 5px 才算拖动（普通点击不受影响）；落点上半部插到前面、
/// 下半部插到后面，松手立即重排并保存到本机数据库。用 pointer 事件实现：Windows 的 WebView2
/// 会把 HTML5 拖放交给系统处理，显示禁止图标。
let conversationDrag: { id: string; startY: number; pointer: number; active: boolean; target?: string; after?: boolean } | null = null;
let suppressConversationClick = false;
function bindConversationDrag(list: HTMLElement, visibleIds: string[]) {
  const clear = () => list.querySelectorAll('.drop-before, .drop-after, .dragging').forEach(item => item.classList.remove('drop-before', 'drop-after', 'dragging'));
  const finish = () => { conversationDrag = null; document.body.classList.remove('conversation-dragging'); clear(); };
  list.onpointerdown = event => {
    const item = (event.target as HTMLElement).closest<HTMLElement>('[data-order-id]');
    if (event.button !== 0 || !item || !(event.target as HTMLElement).closest('.conversation')) return;
    conversationDrag = { id: item.dataset.orderId!, startY: event.clientY, pointer: event.pointerId, active: false };
  };
  list.onpointermove = event => {
    const drag = conversationDrag;
    if (!drag || event.pointerId !== drag.pointer) return;
    if (!drag.active) {
      if (Math.abs(event.clientY - drag.startY) < 5) return;
      drag.active = true;
      list.setPointerCapture(event.pointerId);
      document.body.classList.add('conversation-dragging');
      list.querySelector(`[data-order-id="${CSS.escape(drag.id)}"]`)?.classList.add('dragging');
    }
    event.preventDefault();
    const box = list.getBoundingClientRect();
    if (event.clientY < box.top + 28) list.scrollTop -= 10;
    else if (event.clientY > box.bottom - 28) list.scrollTop += 10;
    list.querySelectorAll('.drop-before, .drop-after').forEach(item => item.classList.remove('drop-before', 'drop-after'));
    const target = [...list.querySelectorAll<HTMLElement>('[data-order-id]')].find(item => {
      const rect = item.getBoundingClientRect();
      return event.clientY >= rect.top && event.clientY < rect.bottom;
    });
    drag.target = undefined;
    if (!target || target.dataset.orderId === drag.id) return;
    const rect = target.getBoundingClientRect();
    drag.target = target.dataset.orderId;
    drag.after = event.clientY > rect.top + Math.min(rect.height, 72) / 2;
    target.classList.add(drag.after ? 'drop-after' : 'drop-before');
  };
  list.onpointerup = event => {
    const drag = conversationDrag;
    if (!drag || event.pointerId !== drag.pointer) return;
    finish();
    if (!drag.active) return;
    suppressConversationClick = true;
    setTimeout(() => { suppressConversationClick = false; }, 0);
    if (drag.target) void moveConversation(visibleIds, drag.id, drag.target, Boolean(drag.after));
  };
  list.onpointercancel = finish;
  // 拖动结束时紧跟着的那次 click 不当作打开会话（列表元素常驻，只绑定一次）。
  if (!list.dataset.dragBound) {
    list.dataset.dragBound = '1';
    list.addEventListener('click', event => { if (suppressConversationClick) { event.stopPropagation(); event.preventDefault(); } }, true);
  }
}

async function moveConversation(visibleIds: string[], moved: string, target: string, after: boolean) {
  const order = visibleIds.filter(id => id !== moved);
  order.splice(order.indexOf(target) + (after ? 1 : 0), 0, moved);
  // 本地先按新顺序换位（只动可见会话占据的位置），与后端的保存规则一致。
  const slots = new Set(order);
  const byId = new Map(conversations.map(conversation => [conversation.id, conversation]));
  let next = 0;
  conversations = conversations.map(conversation => slots.has(conversation.id) ? byId.get(order[next++])! : conversation);
  renderList();
  try {
    await invoke('set_conversation_order', { ids: order });
  } catch (error) {
    toast(errorText(error), true);
    await refreshList();
  }
}

async function refreshList() {
  const generation = ++listGeneration;
  const result = await invoke<Conversation[]>('list_conversations', { search, archived });
  if (generation !== listGeneration) return;
  conversations = result;
  renderList();
  // 问答角标：没打开过的项目群也要看得到有几个问题待答（每个群只在第一次列出时查一次）。
  for (const conversation of result) if (conversation.kind === 'group' && !openInquiries.has(conversation.id)) void refreshInquiries(conversation.id);
  for (const conversation of result) if (conversation.kind === 'group' && !liveBrainJobs.has(conversation.id)) void refreshBrainJobs(conversation.id);
}

/// 手机上留最近几个会话的详情：切回去先用它立刻画出来，后台再取一次，有变化才重画（长会话取一遍要一百多毫秒加解析）。
const detailCache = new Map<string, ConversationDetail>();
const DETAIL_CACHE_SIZE = 4;
const detailStamp = (item: ConversationDetail) => {
  const last = item.messages[item.messages.length - 1];
  return [item.conversation.updated_at, item.messages.length, last?.id, last?.status, last?.content.length, item.chat_questions?.length, item.project_agent_chats?.length].join('|');
};
// 详情回来：只留加载胶囊（随后换页时由 fogOut 带着它化雾淡出），藏着的旧页面直接丢掉。
const endSwitching = () => {
  delete main.dataset.switching;
  const loading = main.querySelector<HTMLElement>(':scope > .switch-loading');
  if (!loading) return;
  for (const node of [...main.children]) if (node !== loading) node.remove();
  setTimeout(() => loading.remove(), 700);
};

async function selectConversation(id: string) {
  const generation = ++detailGeneration;
  const switched = selectedId !== id;
  selectedId = id;
  screen = 'chat';
  // 手机上点下去那一刻 #main 就显示出来，上一个会话的整列消息会白排一遍版：详情回来前先藏起来，换成标题栏加加载胶囊（有缓存就直接画缓存）。
  const narrow = narrowScreen();
  const cached = switched && narrow ? detailCache.get(id) : undefined;
  // 上一次没等到回来就被打断（连点、返回再点别的）留下的隐藏标记和胶囊先清掉，不然这次画出来的页面会被一并藏掉。
  if (!(switched && narrow && !cached)) { delete main.dataset.switching; main.querySelector(':scope > .switch-loading')?.remove(); }
  if (switched && narrow && !cached) {
    main.dataset.switching = '';
    main.querySelector(':scope > .switch-loading')?.remove();
    const target = conversations.find(conversation => conversation.id === id);
    const face = target ? (target.kind === 'direct' ? avatar(globalMember(target.members[0])) : groupFace(target.id)) : '';
    // 标题栏照常，内容区先空着；胶囊靠 CSS 延迟约 150ms 才淡入，更快回来就一直不可见（不闪）。
    main.insertAdjacentHTML('beforeend', `<div class="switch-loading" aria-hidden="true"><header class="chat-header"><div class="chat-heading"><div><h1>${escape(target?.title || '')}</h1></div></div></header><div class="switch-stage"><div class="switch-pill">${face}<span>正在打开</span><span class="switch-dots"><i></i><i></i><i></i></span></div></div></div>`);
  }
  const show = (result: ConversationDetail) => {
    detail = result;
    projectRoomsByGroup.set(id, result.project_agent_chats || []);
    const savedModule = result.project ? localStorage.getItem(`hub.project-module.${id}`) || 'team' : 'team';
    activeProjectModule = (savedModule === 'team' || savedModule === 'inquiries' || savedModule === 'brain-jobs' || result.project_agent_chats.some(chat => chat.agent_id === savedModule)) ? savedModule : 'team';
    if (result.project) { inquiryItems = []; brainOverview = null; void refreshInquiries(id); void refreshBrainJobs(id); }
    renderList();
    renderChat();
  };
  // 先按已知的席位把上次看的板块定下来，免得等详情回来才换高亮、侧栏跳两下。展开与否只听展开钮的。
  const knownProject = (projectRoomsByGroup.get(id)?.length || 0) > 0;
  activeProjectModule = knownProject ? localStorage.getItem(`hub.project-module.${id}`) || 'team' : 'team';
  localStorage.setItem('hub.selected', id);
  renderList();
  // 换到另一个会话（例如新建的排到了最上面）时，侧栏把它滚进视野；同一会话重新载入不动侧栏。
  const list = document.querySelector<HTMLElement>('#conversation-list'), card = list?.querySelector<HTMLElement>('.conversation.active');
  if (switched && list && card) {
    const box = list.getBoundingClientRect(), at = card.getBoundingClientRect();
    if (at.top < box.top) list.scrollTop -= box.top - at.top + 8;
    else if (at.bottom > box.bottom) list.scrollTop += at.bottom - box.bottom + 8;
  }
  if (hudActive) void emit('hud:select', { id });
  if (cached) show(cached);
  try {
    const result = await invoke<ConversationDetail>('get_conversation', { id });
    if (generation !== detailGeneration) return;
    endSwitching();
    if (screen !== 'chat') return;
    // 这份详情自带问答状态，refreshQuestionState 不必为同一个会话再整份取一遍。
    questionsFetched = { id, at: Date.now() };
    if (narrow) { detailCache.delete(id); detailCache.set(id, result); if (detailCache.size > DETAIL_CACHE_SIZE) detailCache.delete(detailCache.keys().next().value!); }
    // 缓存先画过、后台取回来没变化：只换数据，不再重画。
    if (cached && detail?.conversation.id === id && detailStamp(cached) === detailStamp(result)) { detail = result; return; }
    show(result);
  } catch (error) {
    if (generation !== detailGeneration) return;
    endSwitching();
    detailCache.delete(id);
    // 会话已在别处被删除（如另一窗口或后台）：刷新侧栏去掉失效卡片，改选第一个会话。
    if (errorText(error).includes('会话不存在')) {
      toast('这个会话已被删除，已刷新列表', true);
      detail = null; selectedId = ''; localStorage.removeItem('hub.selected');
      await refreshList();
      if (conversations[0]) await selectConversation(conversations[0].id); else renderChat();
      return;
    }
    toast(errorText(error), true);
  }
}

async function selectProjectModule(groupId: string, moduleId: string) {
  if (selectedId !== groupId) await selectConversation(groupId);
  if (!detail || detail.conversation.id !== groupId || !detail.project) return;
  if (moduleId !== 'team' && moduleId !== 'inquiries' && moduleId !== 'brain-jobs' && !detail.project_agent_chats.some(chat => chat.agent_id === moduleId)) return;
  activeProjectModule = moduleId;
  expandedProjectGroup = groupId;
  localStorage.setItem(`hub.project-module.${groupId}`, moduleId);
  renderList();
  renderChat();
}

/// 切会话时先画、之后每批补的消息 HTML 体量：一屏装得下，又不至于让一帧拼几千个节点。按体量不按条数，一条工具调用多的回复能顶几十条短消息。
const MESSAGE_BATCH = 48_000;
/// 手机上每批的体量小一截：每批插入加整列重排要控制在一两帧里，不然切会话后的点按、翻页排在后面。
const narrowScreen = () => matchMedia('(max-width: 600px)').matches;
const messageBatch = () => narrowScreen() ? 6_000 : MESSAGE_BATCH;
/// 从 end 往前画到凑够 budget（至少一条），返回画到哪、拼好的 HTML。
function renderTail(messages: Message[], end: number, budget: number, includeDetails: boolean) {
  const parts: string[] = [];
  let split = end;
  while (split > 0 && budget > 0) { const html = renderMessage(messages[--split], includeDetails); parts.unshift(html); budget -= html.length; }
  return { split, html: parts.join('') };
}
let backfillToken = 0;
/// 把更早的消息从近到远、每次几条补到列表最上面：换页动画放完、浏览器空闲时才做，切换那一帧不卡。
/// 补进来的带 data-backfill，不播新消息浮上来的动画。补的时候保持离底部的距离，人看着的地方不动。
/// 先画的几条还没一屏高时立刻补到满，免得上面空一块、补完又整体下移。
function backfillMessages(box: HTMLElement, older: Message[], head: string, includeDetails: boolean) {
  const token = ++backfillToken;
  const drawn = new Set([...box.children].map(node => (node as HTMLElement).dataset.messageId));
  older = older.filter(message => !drawn.has(message.id));
  let end = older.length;
  if (!end) return;
  const step = () => {
    if (token !== backfillToken || !box.isConnected) return false;
    const { split: start, html } = renderTail(older, end, messageBatch(), includeDetails);
    const template = document.createElement('template');
    template.innerHTML = (start ? '' : head) + html;
    end = start;
    const nodes = [...template.content.children] as HTMLElement[];
    nodes.forEach(node => { node.dataset.backfill = ''; });
    const anchor = box.firstElementChild, before = anchor?.getBoundingClientRect().top ?? 0;
    box.prepend(template.content);
    holdAnchor(box, anchor, before);
    nodes.forEach(restoreOpenedDetails);
    if (!end) syncChatQuestions();
    return end > 0;
  };
  // 盒子不可见（手机在列表页、高度 0）时「不满一屏」恒成立，会把整段历史同步补完：要有高度才补。
  while (end && box.clientHeight > 0 && box.scrollHeight <= box.clientHeight + 40 && step());
  if (!end) return;
  if (narrowScreen()) {
    // 手机上不在后台把整段历史排完（长会话要连着排几秒，点按排在后面）：人翻到离顶部两屏内才补一批，补完位置不动。
    let waiting = false;
    const onScroll = () => {
      if (token !== backfillToken || !box.isConnected) { box.removeEventListener('scroll', onScroll); return; }
      if (waiting || box.scrollTop > box.clientHeight * 2) return;
      waiting = true;
      setTimeout(() => requestIdleCallback(() => { waiting = false; if (token === backfillToken && box.scrollTop <= box.clientHeight * 2 && !step()) box.removeEventListener('scroll', onScroll); }, { timeout: 300 }), 80);
    };
    box.addEventListener('scroll', onScroll, { passive: true });
    return;
  }
  // 批与批之间留出空隙：每批都要把整列重排一遍，背靠背地补会让点按、翻页一直排在后面。
  const later = () => requestIdleCallback(() => { if (step()) setTimeout(later, 120); }, { timeout: 400 });
  setTimeout(later, 560);
}

/// 滚到底。图片、附件这类晚到的内容会在之后几帧把高度撑开，
/// 所以每帧补滚一次，直到高度连续三帧不变（真实高度在 rAF 之后的渲染里才排出来，要隔一帧才读得到）；
/// 用户往上翻了（listPaused）或换了页就停。
function pinToBottom(box: Element | null) {
  if (!box) return;
  let last = -1, steady = 0, frames = 0;
  const pin = () => {
    if (!box.isConnected || listPaused) return;
    box.scrollTop = box.scrollHeight;
    steady = box.scrollHeight === last ? steady + 1 : 0;
    last = box.scrollHeight;
    if (steady < 3 && ++frames < 40) requestAnimationFrame(pin);
  };
  pin();
}

/// 输入框从一行起随内容长高（主窗口最多 200px、HUD 里 96px），和 Hermes 的输入栏一样。
function resizeComposer(input: HTMLTextAreaElement) {
  const cap = document.documentElement.dataset.hud === '1' ? 96 : Math.max(200, composerHeight);
  // 空输入框回到样式表的默认高度（HUD 里是单行），只在有内容时随内容长高。
  if (!input.value) { input.style.height = ''; return; }
  input.style.height = 'auto';
  input.style.height = `${Math.min(input.scrollHeight, cap)}px`;
}

/// 桌面上拖输入框顶上那条分隔线（.composer-resizer，悬停浮出小把手）改输入框高度，双击恢复。
/// 拖出来的高度当文本框的最小高度，记在本机；拖的时候整页锁成上下箭头、不选中文字，消息列表原本在底部就一直贴着底部。
// 下拉框长选项要省略号：base-select 的选中文字排在浏览器内部按钮里，样式够不着，overflow 也被锁成 visible。
// 给每个下拉框补一个规范允许的 <button><selectedcontent>，选中项会自动抄进去，省略号在 theme.css 里排。
if (CSS.supports('appearance', 'base-select')) {
  const fit = (select: HTMLSelectElement) => {
    if (select.multiple || select.firstElementChild?.tagName === 'BUTTON') return;
    const button = document.createElement('button');
    button.type = 'button'; button.className = 'select-face';
    button.append(document.createElement('selectedcontent'));
    select.prepend(button);
  };
  const scan = (node: Node) => {
    if (!(node instanceof Element)) return;
    const select = node.closest('select');
    if (select) fit(select); else node.querySelectorAll('select').forEach(fit);
  };
  scan(document.body);
  new MutationObserver(records => records.forEach(record => record.addedNodes.forEach(scan))).observe(document.body, { childList: true, subtree: true });
}
const COMPOSER_HEIGHT = 'hub.composerHeight';
let composerHeight = Number((() => { try { return localStorage.getItem(COMPOSER_HEIGHT); } catch { return null; } })()) || 0;
const applyComposerHeight = () => composerHeight ? document.documentElement.style.setProperty('--composer-h', `${composerHeight}px`) : document.documentElement.style.removeProperty('--composer-h');
const saveComposerHeight = () => { try { composerHeight ? localStorage.setItem(COMPOSER_HEIGHT, String(composerHeight)) : localStorage.removeItem(COMPOSER_HEIGHT); } catch {} };
applyComposerHeight();
const composerResizer = (event: Event) => (event.target as HTMLElement).closest?.<HTMLElement>('[data-composer-resize]');
document.addEventListener('pointerdown', event => {
  const grip = composerResizer(event);
  const box = grip?.parentElement;
  const input = box?.querySelector<HTMLTextAreaElement>('textarea');
  if (!grip || !box || !input || event.button !== 0) return;
  event.preventDefault();
  grip.setPointerCapture(event.pointerId);
  const list = [...(box.parentElement?.querySelectorAll<HTMLElement>('.messages, .project-agent-chat-messages, .agent-transcript-list') || [])].find(el => el.scrollHeight > el.clientHeight);
  const pinned = !!list && list.scrollHeight - list.scrollTop - list.clientHeight < 40;
  const startY = event.clientY, startH = input.getBoundingClientRect().height;
  const max = () => Math.max(60, Math.round(window.innerHeight * .6));
  let frame = 0, lastY = startY;
  document.documentElement.classList.add('composer-resizing'); box.classList.add('resizing');
  const paint = () => {
    frame = 0;
    composerHeight = Math.round(Math.min(max(), Math.max(24, startH + startY - lastY)));
    applyComposerHeight();
    if (pinned && list) list.scrollTop = list.scrollHeight;
  };
  const move = (e: PointerEvent) => { lastY = e.clientY; frame ||= requestAnimationFrame(paint); };
  const end = () => {
    grip.removeEventListener('pointermove', move); grip.removeEventListener('pointerup', end); grip.removeEventListener('pointercancel', end);
    if (frame) { cancelAnimationFrame(frame); paint(); }
    document.documentElement.classList.remove('composer-resizing'); box.classList.remove('resizing');
    saveComposerHeight();
  };
  grip.addEventListener('pointermove', move); grip.addEventListener('pointerup', end); grip.addEventListener('pointercancel', end);
});
document.addEventListener('dblclick', event => {
  if (!composerResizer(event)) return;
  composerHeight = 0; applyComposerHeight(); saveComposerHeight();
});
const composerResizerHtml = '<div class="composer-resizer" data-composer-resize title="拖动调整输入框高度，双击恢复" aria-hidden="true"></div>';

function renderMessage(message: Message, includeDetails = true) {
  const own = message.sender_id === 'user';
  const labels: Record<Message['status'], string> = { local_only: '已保存到本机 · 尚未发送', pending: '正在提交原生会话', delivered: '已提交原生会话', streaming: '正在等待或接收回复', completed: '回复完成 · 已保存', interrupted: '已停止 · 保留已有内容', failed: '运行失败 · 可以发送新消息重试' };
  // 后端推理块，放在正文之前；没有就不占位。
  // 思考中保持展开（Hermes 那种边想边看，内容随流式增长）；回复结束自动收成一行。
  const streaming = message.status === 'streaming';
  const thoughtBlock = (text: string, live: boolean) => `<details class="thought" data-live="${live}"${live ? ' open' : ''}><summary>${live ? '思考中…' : '已思考'}</summary><div class="thought-body">${escape(text)}</div></details>`;
  // 思考和正文交替出现时按顺序穿插（一段想、一段说）；带提问卡片的回复仍用老布局。
  const flow = includeDetails && !own && !message.content.includes('```tongxi-question') ? thoughtFlow(message.thought || '', message.content) : null;
  const thought = includeDetails ? plainThought(message.thought || '') : '';
  const thoughtHtml = !flow && thought ? thoughtBlock(thought, streaming) : '';
  const toolEvents = includeDetails ? message.tool_events || [] : [];
  // 带位置标记的工具调用穿插在回复里显示；没有标记的（旧消息）仍汇总在回复顶部。
  const placed = new Set(flow?.flatMap(part => part.kind === 'tool' ? [part.text] : []));
  const toolsHtml = toolActivity(toolEvents.filter(event => !placed.has(event.event_id)), escape);
  // 没有回复内容的失败：把原因写进气泡（原生成员的报错只在运行记录里，toast 一闪就没了）。
  const failure = message.status === 'failed' ? Object.values(runtimes).flatMap(runsOf).find(run => run.assistant_message_id === message.id)?.error : '';
  const shown=attachmentText(own?message.content:visibleQuestionReply(message.content,message.status==='streaming'));
  const questionOnly=!own&&message.content.includes('```tongxi-question')&&!shown;
  const portrait = own ? ownFace() : avatar(member(message.sender_id));
  // 正文每一段各占一个气泡（像 CLI 那样一条一条地出），思考穿插其间。
  const lastPart = flow?.[flow.length - 1];
  const toolHtml = (id: string) => { const event = toolEvents.find(item => item.event_id === id); return event ? toolLine(event, escape) : ''; };
  const partsHtml = (parts: FlowPart[]) => parts.map(part => part.kind === 'thought' ? thoughtBlock(part.text, streaming && part === lastPart) : part.kind === 'tool' ? toolHtml(part.text) : `<div class="bubble markdown">${agentMarkdown(attachmentText(part.text), escape)}</div>`).join('');
  const bodyHtml = flow?.length
    ? partsHtml(flow)
    : `<div class="bubble${own ? '' : ' markdown'}">${(own ? escape : (value: string) => agentMarkdown(value, escape))(questionOnly?'':shown || (message.status === 'streaming' ? '正在等待回复…' : message.status === 'interrupted' ? '已停止，尚无回复内容。' : failure ? `运行失败：${failure}` : '本次运行未产生回复内容。'))}</div>`;
  const delivery = `${attachmentHtml(message.content,message.conversation_id,escape)}<div class="message-delivery">${icon('check')}${labels[message.status]}</div>`;
  if (flow?.some(part => part.kind === 'steer')) {
    // 回复中途插过话：插话之前的回复留在原处，插话消息跟在后面，之后的回复在插话下面另起一条。
    const turns: FlowPart[][] = [[]];
    const steered: string[] = [];
    for (const part of flow) if (part.kind === 'steer') { steered.push(part.text); turns.push([]); } else turns[turns.length - 1].push(part);
    const author = (at?: number) => `<div class="message-author"><strong>${escape(member(message.sender_id)?.name || '成员')}</strong>${at ? `<time>${time(at)}</time>` : ''}</div>`;
    const reply = (parts: FlowPart[], at: number | undefined, extra: string, last: boolean) => `<article class="message agent-message">${author(at)}${extra}${parts.length ? partsHtml(parts) : last && streaming ? '<div class="bubble markdown">正在等待回复…</div>' : ''}${last ? delivery : ''}</article>`;
    let html = reply(turns[0], message.created_at, toolsHtml, false);
    steered.forEach((id, index) => {
      const said = detail?.messages.find(item => item.id === id);
      if (said) html += renderMessage(said, includeDetails);
      html += reply(turns[index + 1], said?.created_at, '', index === steered.length - 1);
    });
    return `<div class="message-turn" data-message-id="${escape(message.id)}" data-timeline-at="${message.created_at}" data-timeline-order="0">${html}</div>`;
  }
  return `<article class="message ${own ? 'own' : 'agent-message'} ${includeDetails ? '' : 'project-team-message'}" data-message-id="${escape(message.id)}" data-timeline-at="${message.created_at}" data-timeline-order="0">${includeDetails ? '' : `${portrait}<div class="project-team-message-body">`}<div class="message-author"><strong>${own ? '你' : escape(member(message.sender_id)?.name || '成员')}</strong><time>${time(message.created_at)}</time></div>${thoughtHtml}${toolsHtml}${bodyHtml}${delivery}${includeDetails ? '' : '</div>'}</article>`;
}

function projectChatFor(agentId: string) {
  return detail?.project_agent_chats?.find(chat => chat.agent_id === agentId);
}

function bindProjectChatHost(host: HTMLElement, agentId: string, chatId: string) {
  const input=host.querySelector<HTMLTextAreaElement>('[data-project-agent-chat-input]');
  if(input)mountAttachments(input,chatId,escape,message=>toast(message,true));
  if (host.dataset.bound === 'true') return;
  host.dataset.bound = 'true';
  host.addEventListener('input', event => {
    const target = event.target;
    if (target instanceof HTMLTextAreaElement && target.matches('[data-project-agent-chat-input]')) localStorage.setItem(draftKey(chatId), target.value);
  });
  host.addEventListener('submit', event => {
    if (!(event.target instanceof HTMLFormElement) || !event.target.matches('[data-project-agent-chat-form]')) return;
    event.preventDefault();
    void sendProjectAgentChat(host, agentId, chatId);
  });
  host.addEventListener('keydown', event => {
    const target = event.target;
    if (event.key === 'Escape' && target instanceof HTMLTextAreaElement && target.matches('[data-project-agent-chat-input]')) {
      const stop = host.querySelector<HTMLButtonElement>('[data-stop-project-chat-run]');
      if (stop && !stop.disabled) { event.preventDefault(); stop.click(); return; }
    }
    if (target instanceof HTMLTextAreaElement && target.matches('[data-project-agent-chat-input]') && event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      void sendProjectAgentChat(host, agentId, chatId);
    }
  });
  host.addEventListener('click', event => {
    const target = (event.target as HTMLElement).closest<HTMLButtonElement>('[data-project-agent-chat-share]');
    if (!target) return;
    target.disabled = true;
    void invoke('share_project_agent_message', { groupId: detail?.conversation.id, agentChatId: chatId, messageId: target.dataset.projectAgentChatShare })
      .then(async () => {
        if (detail) detail = await invoke<ConversationDetail>('get_conversation', { id: detail.conversation.id });
        target.textContent = '已分享到团队';
        updateRuntimeControls();
      })
      .catch(error => { target.disabled = false; toast(errorText(error), true); });
  });
  host.addEventListener('click', event => {
    if ((event.target as HTMLElement).closest('[data-open-cli]')) void openInCli(agentId, chatId);
  });
  host.addEventListener('click', event => {
    const button = (event.target as HTMLElement).closest<HTMLButtonElement>('[data-clear-chat]');
    if (!button || !armed(button, '确认清空？删了找不回来')) return;
    delete button.dataset.armed; button.textContent = '清空聊天记录'; button.classList.remove('danger');
    button.disabled = true;
    void invoke('clear_project_chat', { conversationId: chatId })
      .then(() => { toast('聊天记录已清空，下一条消息从新会话开始'); return refreshProjectAgentChat(chatId); })
      .catch(error => toast(errorText(error), true))
      .finally(() => { button.disabled = false; });
  });
  host.addEventListener('click', event => {
    const target = (event.target as HTMLElement).closest<HTMLButtonElement>('[data-stop-project-chat-run]');
    if (!target) return;
    target.disabled = true;
    const stop = () => invoke<RuntimeSnapshot>(`cancel_${harnessKey(agentId)}_run`, { conversationId: chatId }).then(snapshot => adoptRuntime(snapshot, agentId));
    // 主脑第一次点停止先写交接（它写完自己收尾），两分钟还没停或再点一次就直接停。
    const wrap = agentId.endsWith('-brain') && !wrappingBrains.has(chatId)
      ? invoke<boolean>('brain_wrap_up', { conversationId: chatId })
      : Promise.resolve(false);
    void wrap
      .then(wrapping => {
        if (!wrapping) { wrappingBrains.delete(chatId); return stop(); }
        wrappingBrains.add(chatId);
        target.disabled = false;
        toast(`${ld(0, 1)}先写交接再停，最多等两分钟；要立即停再点一次停止`);
        window.setTimeout(() => { if (wrappingBrains.delete(chatId)) void stop().catch(() => {}); }, 120_000);
      })
      .catch(error => { target.disabled = false; toast(errorText(error), true); });
  });
}

let projectTranscript: AgentTranscript | null = null;
// 点过一次停止、正在写交接的主脑会话。
const wrappingBrains = new Set<string>();

function disposeProjectTranscript() {
  projectTranscript?.dispose();
  projectTranscript = null;
}

function syncProjectAgentChat(host: HTMLElement, agentId: string, chat: ConversationDetail) {
  const viewport = host.querySelector<HTMLElement>('.project-agent-chat-messages');
  if (!viewport || !host.isConnected) return;
  if (projectTranscript?.viewport !== viewport) {
    disposeProjectTranscript();
    projectTranscript = new AgentTranscript(viewport, { escape, name: id => id === 'hub' ? '同席' : member(id).name, empty: agentEmpty(member(agentId).name, escape) });
  }
  projectTranscript!.update(agentTimeline(agentId, chat, runtimes[agentId]));
  syncChatQuestions();
  const stop = host.querySelector<HTMLButtonElement>('[data-stop-project-chat-run]');
  if (busyIn(runtimes[agentId], chat.conversation.id)) {
    if (!stop) host.querySelector('.project-agent-chat-heading')?.insertAdjacentHTML('beforeend', '<button type="button" class="text-button stop-reply" data-stop-project-chat-run title="停止当前回复（Esc）"><span class="stop-glyph" aria-hidden="true"></span>停止</button>');
  } else stop?.remove();
  // 本会话自己的回复进行中时不锁输入框，Enter 即插话；其他会话占用成员时才锁。
  const steering = liveReply(agentId, chat.conversation.id);
  const cli = handedOff(agentId, chat.conversation.id);
  const blocked = cli || (!steering && busyIn(runtimes[agentId], chat.conversation.id)) || runtimes[agentId]?.connection !== 'connected';
  const cliButton = host.querySelector<HTMLButtonElement>('[data-open-cli]');
  if (cliButton) {
    cliButton.textContent = cli ? '收回到同席' : '在 CLI 中打开';
    // 手机上「在 CLI 中打开」是桌面动作（要在这台电脑上开终端），只在已经交给 CLI 时露出「收回到同席」；
    // 否则这条会话在手机上一直发不出消息。
    cliButton.hidden = isRemote && !cli;
  }
  const clear = host.querySelector<HTMLButtonElement>('[data-clear-chat]');
  if (clear) clear.hidden = cli || !chat.messages.length || busyIn(runtimes[agentId], chat.conversation.id);
  const input = host.querySelector<HTMLTextAreaElement>('[data-project-agent-chat-input]');
  const send = host.querySelector<HTMLButtonElement>('[data-project-agent-chat-send]');
  if (input) input.disabled = blocked;
  if (send) send.disabled = blocked;
}

async function loadProjectAgentChat(host: HTMLElement, agentId: string) {
  const chat = projectChatFor(agentId);
  if (!chat) return;
  bindProjectChatHost(host, agentId, chat.conversation_id);
  try {
    const saved = await invoke<ConversationDetail>('get_conversation', { id: chat.conversation_id });
    projectAgentChatDetails.set(chat.conversation_id, saved);
    questionsFetched = { id: chat.conversation_id, at: Date.now() };
    if (!host.isConnected || activeProjectAgent() !== agentId) return;
    const initialLoad = !host.querySelector('.project-agent-chat-heading');
    if (initialLoad) {
      host.innerHTML = agentChatChrome(member(agentId).name, escape, icon('arrow'));
      bindProjectChatHost(host, agentId, chat.conversation_id);
      const input = host.querySelector<HTMLTextAreaElement>('[data-project-agent-chat-input]')!;
      input.value = readDraft(chat.conversation_id);
      resizeComposer(input);
    }
    syncProjectAgentChat(host, agentId, saved);
  } catch (error) { host.innerHTML = `<p class="workflow-error">${escape(errorText(error))}</p>`; }
}

async function refreshProjectAgentChat(chatId: string) {
  try {
    const saved = await invoke<ConversationDetail>('get_conversation', { id: chatId });
    projectAgentChatDetails.set(chatId, saved);
    if (!detail || saved.conversation.kind !== 'direct') return;
    const groupId = detail.conversation.id;
    const refreshedGroup = await invoke<ConversationDetail>('get_conversation', { id: groupId });
    if (selectedId === groupId) { detail = refreshedGroup; projectRoomsByGroup.set(groupId, refreshedGroup.project_agent_chats || []); renderList(); updateRuntimeControls(); }
    const mapping = detail.project_agent_chats?.find(chat => chat.conversation_id === chatId);
    if (mapping && activeProjectAgent() === mapping.agent_id) {
      const host = main.querySelector<HTMLElement>(`.project-agent-chat[data-project-chat-id="${chatId}"]`);
      if (host) {
        if (!host.querySelector('.project-agent-chat-heading')) await loadProjectAgentChat(host, mapping.agent_id);
        else syncProjectAgentChat(host, mapping.agent_id, saved);
      }
    } else if (activeProjectAgent()) {
      const viewing = projectChatFor(activeProjectAgent()!);
      const host = viewing && main.querySelector<HTMLElement>(`.project-agent-chat[data-project-chat-id="${viewing.conversation_id}"]`);
      if (viewing && host) await loadProjectAgentChat(host, viewing.agent_id);
    }
  } catch { /* keep the persisted transcript visible on transient refresh errors */ }
}

async function sendProjectAgentChat(host: HTMLElement, agentId: string, chatId: string) {
  const input = host.querySelector<HTMLTextAreaElement>('[data-project-agent-chat-input]');
  if(attachmentsBusy(chatId)){toast('附件正在保存，请稍后发送',true);return;}
  const text = composeMessage(chatId,input?.value||'');
  if (!text || !detail) return;
  if (runtimes[agentId]?.connection !== 'connected') { toast(`请先连接${member(agentId).name}`, true); return; }
  if (input && liveReply(agentId, chatId)) {
    const outcome = await steerReply(agentId, chatId, input);
    if (outcome === 'resend') return sendProjectAgentChat(host, agentId, chatId);
    if (outcome) {
      const saved = await invoke<ConversationDetail>('get_conversation', { id: chatId });
      projectAgentChatDetails.set(chatId, saved);
      syncProjectAgentChat(host, agentId, saved);
      projectTranscript?.latest();
    }
    return;
  }
  if (busyIn(runtimes[agentId], chatId)) { toast(`${member(agentId).name} 正在私聊回复`, true); return; }
  const button = host.querySelector<HTMLButtonElement>('[data-project-agent-chat-send]');
  if (button) { button.disabled = true; button.textContent = '发送中…'; }
  try {
    await invoke<RunRecord>(`send_${harnessKey(agentId)}_message`, { conversationId: chatId, messageId: crypto.randomUUID(), content: text });
    submittedAttachments(chatId,text);
    if (input?.value.trim() === attachmentText(text)) input.value = '';
    if (readDraft(chatId).trim() === attachmentText(text)) localStorage.removeItem(draftKey(chatId));
    const saved = await invoke<ConversationDetail>('get_conversation', { id: chatId });
    projectAgentChatDetails.set(chatId, saved);
    syncProjectAgentChat(host, agentId, saved);
    projectTranscript?.latest();
  } catch (error) { toast(errorText(error), true); }
  finally { if (button) { button.disabled = false; button.innerHTML = `发送${icon('arrow')}`; } }
}

/// 侧栏“成员与服务”的数字跟着已连接的成员数变，悬停能看到总数。
function updateMemberCount() {
  const pill = document.querySelector<HTMLElement>('#member-count');
  if (!pill) return;
  const connected = agents.filter(agent => runtimes[agent.id]?.connection === 'connected').length;
  pill.textContent = String(connected);
  pill.title = `已连接 ${connected} 位 · 共 ${agents.length} 位成员`;
}

function updateRuntimeControls() {
  updateMemberCount();
  if (detail?.project && (activeProjectModule === 'inquiries' || activeProjectModule === 'brain-jobs')) return;
  if (screen !== 'chat' || !detail || detail.conversation.id !== selectedId) return;
  const projectAgentId = activeProjectAgent();
  if (projectAgentId) {
    const snapshot = runtimes[projectAgentId];
    const badge = main.querySelector('#project-agent-connection');
    if (badge) badge.innerHTML = `<span class="status-dot ${snapshot.connection === 'connected' ? '' : 'muted'}"></span>${snapshot.connection === 'connected' ? '已连接' : snapshot.connection === 'connecting' ? '正在连接' : '未连接'}`;
    const connect = main.querySelector<HTMLButtonElement>('#connect-project-agent');
    if (connect) { connect.hidden = snapshot.connection === 'connected'; connect.disabled = snapshot.connection === 'connecting'; connect.textContent = snapshot.connection === 'connecting' ? '正在连接…' : `连接 ${member(projectAgentId).name}`; }
    const chat = projectChatFor(projectAgentId);
    const host = chat && main.querySelector<HTMLElement>(`.project-agent-chat[data-project-chat-id="${chat.conversation_id}"]`);
    const saved = chat && projectAgentChatDetails.get(chat.conversation_id);
    if (host && saved) syncProjectAgentChat(host, projectAgentId, saved);
    return;
  }
  const isNative = nativeChat();
  const selectedRun = runIn(currentRuntime(), selectedId);
  const currentRun = liveRun(selectedRun);
  const badge = main.querySelector('.connection-badge');
  if (badge) paintBadge(badge, isNative && currentRuntime().connection === 'connected', isNative ? connectionLabel() : '待接入');
  main.querySelectorAll('.member-card').forEach((card, index) => {
    const snapshot = runtimes[detail!.conversation.members[index]];
    if (snapshot) card.querySelector('small')!.innerHTML = `<span class="status-dot ${snapshot.connection === 'connected' ? '' : 'muted'}"></span>${snapshot.connection === 'connected' ? '接口已连接' : snapshot.connection === 'connecting' ? '正在连接' : '未连接'} · ${escape(member(detail!.conversation.members[index]).location)}`;
  });
  main.querySelectorAll<HTMLElement>('[data-stack-agent]').forEach(item => item.classList.toggle('online', runtimes[item.dataset.stackAgent!]?.connection === 'connected'));
  const connect = main.querySelector<HTMLButtonElement>(`#connect-${harnessKey()}`);
  if (connect) { connect.hidden = currentRuntime().connection === 'connected'; connect.disabled = currentRuntime().connection === 'connecting'; connect.textContent = currentRuntime().connection === 'connecting' ? '正在连接…' : `连接 ${member(currentAgentId()).name}`; }
  const send = main.querySelector<HTMLButtonElement>(`#send-${harnessKey()}`);
  const steering = liveReply(currentAgentId(), selectedId);
  if (send) {
    send.disabled = detail.conversation.archived || sending || handedOff(currentAgentId(), selectedId) || (!steering && (settingsPending > 0 || runBusy())) || currentRuntime().connection !== 'connected';
    const label = steering ? (NATIVE_STEER.has(currentAgentId()) ? '插话引导' : '停止并发送') : `发送给 ${escape(member(currentAgentId()).name)}`;
    if (send.dataset.label !== label) { send.dataset.label = label; send.innerHTML = `${label}${icon('arrow')}`; }
  }
  const cancel = main.querySelector<HTMLButtonElement>(`#cancel-${harnessKey()}`);
  if (cancel) { cancel.hidden = !currentRun; cancel.disabled = selectedRun?.status === 'cancelling'; cancel.innerHTML = selectedRun?.status === 'cancelling' ? '正在停止…' : '<span class="stop-glyph" aria-hidden="true"></span>停止'; cancel.title = '停止当前回复（Esc）'; }
  const cliButton = main.querySelector<HTMLButtonElement>('#open-cli');
  const cli = handedOff(currentAgentId(), selectedId);
  if (cliButton) { cliButton.title = cliButton.ariaLabel = cli ? '收回到同席' : '在 CLI 中打开'; cliButton.classList.toggle('active', cli); }
  const note = main.querySelector('#runtime-note');
  if (note && isNative && cli) note.textContent = `这条会话已交给 ${member(currentAgentId()).name} 的 CLI，同席暂停使用；关闭 CLI 窗口或点“收回到同席”后继续。`;
  else if (note && isNative) note.textContent = currentRuntime().error || (currentRun ? (selectedRun?.status === 'starting' ? '正在准备原生会话…' : selectedRun?.status === 'cancelling' ? '等待原生停止确认…' : `正在接收 ${member(currentAgentId()).name} 回复… 可直接输入插话${NATIVE_STEER.has(currentAgentId()) ? '引导，不会打断' : '，发送时会先停止当前回复'} · Esc 停止`) : currentRuntime().connection === 'connected' ? (currentAgentId() === 'albion-wsl' ? `${member(currentAgentId()).name} 已连接。` : `${member(currentAgentId()).name} 已连接；原生工具和问答可用。`) : currentRuntime().connection === 'connecting' ? `正在连接 ${member(currentAgentId()).name}…` : `${member(currentAgentId()).name} 未连接；连接后才能发送。`);
  // 状态行前面的小圆点跟着变色：回复中、已连接、连接中、出错或没连。
  if (note && isNative) note.parentElement!.dataset.state = cli ? 'away' : currentRuntime().error ? 'error' : currentRun ? 'busy' : currentRuntime().connection === 'connected' ? 'ready' : currentRuntime().connection === 'connecting' ? 'connecting' : 'off';
  renderLiveSettings();
  updateDiscussionControls();
  updateProjectControls();
  // 流式事件有时几毫秒来一个、每次一两个字：回复区一帧最多重画一次。
  if (!liveFrame) liveFrame = requestAnimationFrame(() => { liveFrame = 0; paintLiveMessages(); });
}

function paintLiveMessages() {
  if (!detail || !selectedId) return;
  for (const snapshot of Object.values(runtimes)) for (const active of runsOf(snapshot)) {
    if (active.conversation_id !== selectedId || (!liveRun(active) && !detail.messages.some(message => message.id === active.assistant_message_id))) continue;
    const messages = main.querySelector('#messages');
    if (!messages) return;
    const old = messages.querySelector<HTMLElement>(`[data-message-id="${active.assistant_message_id}"]`);
    // 内容没变就不重画：否则别的成员在流式时，这里已说完的回复也跟着每帧重建，点不开折叠、选不中文字。
    const paint = `${active.status}|${active.text.length}|${active.thought?.length || 0}|${detail.messages.length}|${(active.tool_events || []).map(tool => `${tool.event_id}:${tool.status}:${tool.output?.length || 0}`).join(',')}`;
    if (old?.dataset.paint === paint) continue;
    const thoughtScroll = captureThoughtScroll(old);
    const toolState = captureToolState(old);
    const html = renderMessage({ id: active.assistant_message_id, conversation_id: selectedId, sender_id: active.agent_id, content: active.text, thought: active.thought, tool_events: active.tool_events, status: liveRun(active) ? 'streaming' : active.status as Message['status'], created_at: detail.messages.find(message => message.id === active.assistant_message_id)?.created_at || Date.now() }, detail.conversation.kind !== 'group');
    const nearBottom = messages.scrollHeight - messages.scrollTop - messages.clientHeight < 120;
    // 能就地更新就不整条替换：思考框的节点留着，用户往上翻的滚动不会被每帧的重画打断。
    const patched = !!old && patchMessage(old, html);
    if (!patched && old) old.outerHTML = html;
    else if (!old) { messages.querySelector('.welcome')?.remove(); messages.insertAdjacentHTML('beforeend', html); }
    const updated = messages.querySelector<HTMLElement>(`[data-message-id="${active.assistant_message_id}"]`);
    // 插话已经挪进这条回复里显示，去掉按时间单独排的那一份。
    for (const id of steerIds(active.thought)) for (const node of messages.querySelectorAll(`[data-message-id="${CSS.escape(id)}"]`)) if (!updated?.contains(node)) node.remove();
    if (updated) {
      updated.dataset.paint = paint;
      if (!patched) restoreThoughtScroll(updated, thoughtScroll);
      restoreToolState(updated, toolState);
      restoreOpenedDetails(updated);
    }
    if (nearBottom && !listPaused) pinToBottom(messages);
  }
  syncChatQuestions();
}

/// 用户亲手展开/收起过的折叠块（消息 id + 第几个）：整页重画、流式重画后照这个恢复，不会一点开就被关掉。
const openedDetails = new Map<string, boolean>();
function detailsKey(details: HTMLDetailsElement) {
  const owner = details.closest<HTMLElement>('[data-message-id]');
  return owner ? `${owner.dataset.messageId}:${[...owner.querySelectorAll('details')].indexOf(details)}` : '';
}
function restoreOpenedDetails(root: ParentNode) {
  for (const details of root.querySelectorAll<HTMLDetailsElement>('details')) {
    const chosen = openedDetails.get(detailsKey(details));
    if (chosen !== undefined && details.open !== chosen) openInstantly(details, chosen);
  }
}
/// 程序改开合不播展开动画：重绘后还原用户选的开合（不然每次刷新都抖一下）、跳过去看一件活，都要立刻到位。
function openInstantly(details: HTMLDetailsElement, open: boolean) {
  details.classList.add('instant'); details.open = open; void details.offsetHeight; details.classList.remove('instant');
}
/// 消息列表跟不跟到底：用户往上翻就停，自己翻回底部再跟（理由同思考框，见 thought_scroll）。
main.addEventListener('wheel', event => {
  const target = event.target as Element | null;
  if (event.deltaY < 0 && target?.closest('#messages') && !target.closest('.thought-body')) listPaused = true;
}, { passive: true });
main.addEventListener('scroll', event => {
  const list = event.target;
  if (!(list instanceof HTMLElement) || list.id !== 'messages') return;
  const gap = list.scrollHeight - list.scrollTop - list.clientHeight;
  // 只有「往下翻到底」才恢复跟随：内容长高、补旧消息也会让离底部变近，那不是人在往下翻。
  if (list.scrollTop < listTop && gap > 4) listPaused = true;
  else if (list.scrollTop > listTop && gap <= 4) listPaused = false;
  listTop = list.scrollTop;
}, { capture: true, passive: true });
main.addEventListener('click', event => {
  const details = (event.target as Element | null)?.closest('summary')?.parentElement;
  if (!(details instanceof HTMLDetailsElement) || !details.closest('#messages')) return;
  const key = detailsKey(details);
  if (key) openedDetails.set(key, !details.open);
});

async function connectAgent(agentId = currentAgentId()) {
  try { adoptRuntime(await invoke<RuntimeSnapshot>(`connect_${harnessKey(agentId)}`), agentId); rememberPick(baseAgent(agentId), true); updateRuntimeControls(); if (screen === 'services') renderServices(); toast(`${globalMember(baseAgent(agentId)).name} 原生接口已连接`); }
  catch (error) { toast(errorText(error), true); }
}
async function disconnectAgent(agentId = currentAgentId()) {
  try { adoptRuntime(await invoke<RuntimeSnapshot>(`disconnect_${harnessKey(agentId)}`), agentId); rememberPick(baseAgent(agentId), false); updateRuntimeControls(); if (screen === 'services') renderServices(); toast(`${globalMember(baseAgent(agentId)).name} 已断开`); }
  catch (error) { toast(errorText(error), true); }
}

/// 原生支持中途插话的成员：Codex（turn/steer）与 Claude（写入运行中会话）。其他成员先停止当前回复再发送。
const NATIVE_STEER = new Set(['codex-win', 'claude-win']);
const liveReply = (agentId: string, conversationId: string) => {
  const run = runIn(runtimes[agentId], conversationId);
  return liveRun(run) && run!.status !== 'cancelling';
};

/// 回复进行中插话。原生支持的成员不打断、把引导追加进当前回复，返回存好的消息；
/// 其他成员先停止当前回复，等确认停止后返回 'resend'，由调用方按普通消息发送。
/// 正在停下当前回复、停下后再发出的会话（没有原生插话的成员）。
const waitingSends = new Set<string>();

/// 不支持中途插话的成员：停掉当前回复，等它真停下来。
async function interruptReply(agentId: string, conversationId: string) {
  toast(`${member(agentId).name} 不支持中途插话，先停下这次回复再发出你的消息`);
  try { adoptRuntime(await invoke<RuntimeSnapshot>(`cancel_${harnessKey(agentId)}_run`, { conversationId }), agentId); }
  catch (error) { toast(errorText(error), true); return false; }
  for (let waited = 0; waited < 30_000 && busyIn(runtimes[agentId], conversationId); waited += 300) await new Promise(resolve => setTimeout(resolve, 300));
  if (busyIn(runtimes[agentId], conversationId)) { toast(`${member(agentId).name} 还没停下，稍后再发`, true); return false; }
  return true;
}

async function steerReply(agentId: string, conversationId: string, input: HTMLTextAreaElement): Promise<Message | 'resend' | null> {
  if (attachmentsBusy(conversationId)) { toast('附件正在保存，请稍后发送', true); return null; }
  const content = composeMessage(conversationId, input.value);
  if (!content) { input.focus(); return null; }
  const native = NATIVE_STEER.has(baseAgent(agentId));
  if (native) {
    try {
      const message = await invoke<Message>('steer_agent_message', { agentId: baseAgent(agentId), conversationId, messageId: crypto.randomUUID(), content });
      submittedAttachments(conversationId, content);
      if (input.value.trim() === attachmentText(content)) { input.value = ''; resizeComposer(input); }
      if (readDraft(conversationId).trim() === attachmentText(content)) localStorage.removeItem(draftKey(conversationId));
      toast(`已插话，${member(agentId).name} 会在下一步采纳`);
      return message;
    } catch (error) { toast(errorText(error), true); return null; }
  }
  // 没有原生插话的成员（Hermes、DSH、OpenCode、Antigravity）：先停掉这次回复，再把这条作为新消息发出。
  if (waitingSends.has(conversationId)) { toast('正在停止上一条回复，停下后会发出'); return null; }
  waitingSends.add(conversationId);
  try { if (!await interruptReply(agentId, conversationId)) return null; }
  finally { waitingSends.delete(conversationId); }
  return 'resend';
}

async function sendNative() {
  if (detail && nativeChat() && !sending && !detail.conversation.archived && liveReply(currentAgentId(), detail.conversation.id)) {
    const input = main.querySelector<HTMLTextAreaElement>('#message-input')!;
    const conversationId = detail.conversation.id;
    sending = true; updateRuntimeControls();
    let outcome: Message | 'resend' | null = null;
    try { outcome = await steerReply(currentAgentId(), conversationId, input); }
    finally { sending = false; updateRuntimeControls(); }
    if (outcome === 'resend') return sendNative();
    if (outcome && selectedId === conversationId && detail) {
      detail.messages.push(outcome);
      const messages = main.querySelector<HTMLElement>('#messages');
      if (messages && !messages.querySelector(`[data-message-id="${CSS.escape(outcome.id)}"]`)) { messages.insertAdjacentHTML('beforeend', renderMessage(outcome, detail.conversation.kind !== 'group')); pinToBottom(messages); }
    }
    return;
  }
  if (!detail || !nativeChat() || sending || settingsPending > 0 || runBusy() || handedOff(currentAgentId(), selectedId) || detail.conversation.archived || currentRuntime().connection !== 'connected') return;
  const input = main.querySelector<HTMLTextAreaElement>('#message-input')!;
  if(attachmentsBusy(detail.conversation.id)){toast('附件正在保存，请稍后发送',true);return;}
  const content = composeMessage(detail.conversation.id,input.value);
  if (!content) { input.focus(); return; }
  const id = detail.conversation.id;
  if (!pendingSend || pendingSend.conversationId !== id || pendingSend.content !== content) pendingSend = { conversationId: id, messageId: crypto.randomUUID(), content };
  const request = pendingSend;
  sending = true; updateRuntimeControls();
  try {
    await invoke<RunRecord>(`send_${harnessKey()}_message`, request);
    pendingSend = null;
    submittedAttachments(id,content);
    if (readDraft(id).trim() === attachmentText(content)) localStorage.removeItem(draftKey(id));
    await refreshList();
    if (selectedId === id && screen === 'chat') await selectConversation(id);
  } catch (error) { toast(errorText(error), true); }
  finally { sending = false; updateRuntimeControls(); }
}

/// 在新终端里用该成员自己的 CLI 打开这条原生会话（同一个会话库，回到同席也能接着聊）。
/// 交给 CLI 使用中的（会话|成员）。期间同席暂停发送，CLI 窗口关闭后后端自动收回。
const cliHandoffs = new Set<string>();
const handedOff = (agentId: string, conversationId: string | null) => cliHandoffs.has(`${conversationId}|${agentId}`);
function adoptCliHandoffs(list: { conversation_id: string; agent_id: string }[]) {
  const next = new Set(list.map(item => `${item.conversation_id}|${item.agent_id}`));
  cliHandoffs.clear();
  next.forEach(key => cliHandoffs.add(key));
  updateRuntimeControls();
}

/// CLI 关闭、会话回到同席：CLI 里新增的对话已由后端补进聊天记录，重新载入正在看的会话。
function cliReturned(conversationId: string, agentId: string, imported: number) {
  cliHandoffs.delete(`${conversationId}|${agentId}`);
  toast(`${member(agentId).name} 的 CLI 已关闭，会话回到同席${imported ? `，已补上 CLI 里的 ${imported} 条对话` : ''}`);
  void refreshList();
  if (selectedId === conversationId) void selectConversation(conversationId);
  if (projectAgentChatDetails.has(conversationId)) void refreshProjectAgentChat(conversationId);
  updateRuntimeControls();
}

/// 把会话移交给该成员自己的 CLI（同一条原生会话），同席暂停使用；已移交时改为收回。
async function openInCli(agentId: string, conversationId: string) {
  if (handedOff(agentId, conversationId)) {
    if (!confirm(`收回到同席会结束 ${member(agentId).name} 的 CLI 窗口（CLI 里已说的内容都保存在会话里）。继续？`)) return;
    try { await invoke('reclaim_cli_session', { conversationId, agentId: baseAgent(agentId) }); }
    catch (error) { toast(errorText(error), true); }
    return;
  }
  try { await invoke('open_in_cli', { conversationId, agentId: baseAgent(agentId) }); toast(`已交给 ${member(agentId).name} 的 CLI；同席暂停这条会话，关闭 CLI 窗口后自动收回`); }
  catch (error) { toast(errorText(error), true); }
}

async function cancelNative() {
  const agentId = currentAgentId();
  const conversationId = selectedId;
  try { adoptRuntime(await invoke<RuntimeSnapshot>(`cancel_${harnessKey(agentId)}_run`, { conversationId }), agentId); updateRuntimeControls(); }
  catch (error) { toast(errorText(error), true); }
}

function renderDiscussionControls() {
  if (!detail || detail.conversation.kind !== 'group') return;
  const host = main.querySelector('#discussion-controls')!;
  if (detail.project) { host.innerHTML = ''; (host as HTMLElement).hidden = true; return; }
  (host as HTMLElement).hidden = false;
  const options = groupOptions();
  host.innerHTML = `<div class="discussion-options"><span>参与讨论</span>${detail.conversation.members.map(id => `<label><input type="checkbox" data-discussion-member="${escape(id)}" ${options.participants.includes(id) ? 'checked' : ''}>${escape(member(id).name)}</label>`).join('')}<label class="rounds-label">轮次<select id="discussion-rounds" aria-label="讨论轮次">${[1, 2, 3].map(round => `<option value="${round}" ${round === options.rounds ? 'selected' : ''}>${round} 轮</option>`).join('')}</select></label><button type="button" id="connect-discussion" class="text-button">连接参与成员</button></div><div id="discussion-status" class="discussion-status" role="status" aria-live="polite"></div>`;
  const save = () => {
    localStorage.setItem(`hub.discussion.${detail!.conversation.id}`, JSON.stringify({ participants: [...host.querySelectorAll<HTMLInputElement>('[data-discussion-member]:checked')].map(input => input.dataset.discussionMember!), rounds: Number(host.querySelector<HTMLSelectElement>('#discussion-rounds')!.value) }));
    updateDiscussionControls();
  };
  host.querySelectorAll('input,select').forEach(input => input.addEventListener('change', save));
  host.querySelector('#connect-discussion')!.addEventListener('click', () => void connectDiscussion());
}

function updateDiscussionControls() {
  queueMicrotask(paintToolChips);
  if (!detail || detail.conversation.kind !== 'group' || screen !== 'chat') return;
  const host = main.querySelector<HTMLElement>('#discussion-controls');
  const groupSend = main.querySelector<HTMLButtonElement>('#send-discussion');
  if (detail.project) {
    if (host) host.hidden = true;
    const members = detail.conversation.members.filter(agent => agent !== 'albion-wsl');
    const connected = members.every(agent => runtimes[agent]?.connection === 'connected');
    const available = members.length > 0;
    if (groupSend) {
      groupSend.textContent = '发送';
      groupSend.disabled = !available || discussionBusy(currentDiscussion()) || discussionBusy(latestDiscussion) || sending || groupConnecting || settingsPending > 0 || detail.conversation.archived;
    }
    const projectInput = main.querySelector<HTMLTextAreaElement>('#message-input');
    if (projectInput) projectInput.placeholder = '说说要做什么…';
    const save = main.querySelector<HTMLButtonElement>('#save-message');
    if (save) save.disabled = detail.conversation.archived || sending;
    const note = main.querySelector('#runtime-note');
    if (note) note.textContent = available ? `项目群聊 · 你的话交给${ld(1, 0)}，这里只看${ld(1, 1)}和成员的进展摘要；细节在各自的会话里。` : '项目里还没有成员。';
    const badge = main.querySelector('.connection-badge');
    if (badge) paintBadge(badge, connected, connected ? '项目组已连接' : '请连接项目成员');
    return;
  }
  if (host) host.hidden = false;
  const job = currentDiscussion();
  const busy = discussionBusy(job);
  const options = groupOptions();
  const allReady = options.participants.length >= 2 && options.participants.every(id => runtimes[id]?.connection === 'connected' && !busyIn(runtimes[id], selectedId));
  const anotherBusy = discussionBusy(latestDiscussion) && latestDiscussion?.conversation_id !== selectedId;
  const locked = busy || sending || groupConnecting || detail.conversation.archived;
  main.querySelectorAll<HTMLInputElement | HTMLSelectElement>('[data-discussion-member], #discussion-rounds').forEach(input => { input.disabled = locked; });
  const connect = main.querySelector<HTMLButtonElement>('#connect-discussion');
  if (connect) { connect.disabled = locked || options.participants.length < 2; connect.textContent = groupConnecting ? '正在连接…' : allReady ? '参与成员已连接' : '连接参与成员'; }
  const send = groupSend;
  if (send) send.disabled = locked || settingsPending > 0 || !allReady || anotherBusy;
  const stop = main.querySelector<HTMLButtonElement>('#cancel-discussion');
  if (stop) { stop.hidden = !busy; stop.disabled = job?.status === 'cancelling'; stop.textContent = job?.status === 'cancelling' ? '正在停止…' : '停止讨论'; }
  const save = main.querySelector<HTMLButtonElement>('#save-message');
  if (save) save.disabled = locked;
  const status = main.querySelector('#discussion-status');
  const labels: Record<Discussion['status'], string> = { running: '讨论进行中', cancelling: '等待当前成员停止，后续发言已取消', completed: '讨论已完成', interrupted: '讨论已停止', failed: '讨论失败' };
  const active = job?.turns.find(turn => ['starting', 'running', 'cancelling'].includes(turn.status));
  if (status) status.textContent = job ? `${labels[job.status]} · ${job.turns.filter(turn => turn.status === 'completed').length}/${job.participants.length * job.rounds} 次发言${active ? ` · 第 ${active.round} 轮 ${member(active.agent_id).name}` : ''}${job.error ? ` · ${job.error}` : ''}` : anotherBusy ? '另一个群聊正在讨论，请等待或在该群停止。' : '选择二至五位成员，按顺序共享群内发言。' + member('albion-wsl').name + '暂时只参加私聊。';
  const note = main.querySelector('#runtime-note');
  // 群聊状态已经在标题栏的徽标里，这一行说明不再常驻。
  if (note) (note.parentElement as HTMLElement).hidden = true;
  const badge = main.querySelector('.connection-badge');
  if (badge) paintBadge(badge, allReady, busy ? '正在讨论' : allReady ? '可开始讨论' : '请连接参与成员');
}

/// 标题旁的连接状态只留一个圆点，文字放进悬停提示。
function paintBadge(badge: Element, on: boolean, text: string) {
  badge.innerHTML = `<span class="status-dot ${on ? '' : 'muted'}"></span>`;
  badge.setAttribute('title', text); badge.setAttribute('aria-label', text);
}

async function connectDiscussion() {
  if (!detail || groupConnecting || discussionBusy(currentDiscussion())) return;
  const participants = groupOptions().participants;
  groupConnecting = true; updateRuntimeControls();
  try { for (const id of participants) if (runtimes[id].connection !== 'connected') await connectAgent(id); }
  finally { groupConnecting = false; updateRuntimeControls(); }
}

async function connectProjectMembers() {
  if (!detail || !detail.project || groupConnecting) return;
  groupConnecting = true; updateRuntimeControls();
  try {
    for (const id of detail.conversation.members.filter(agent => agent !== 'albion-wsl')) {
      if (runtimes[id]?.connection !== 'connected') await connectAgent(id);
    }
  } finally { groupConnecting = false; updateRuntimeControls(); }
}

async function sendGroupMessage() {
  await settingsQueue;
  if (!detail || detail.conversation.kind !== 'group' || sending || detail.conversation.archived || discussionBusy(currentDiscussion()) || discussionBusy(latestDiscussion)) return;
  const id = detail.conversation.id;
  if(attachmentsBusy(id)){toast('附件正在保存，请稍后发送',true);return;}
  const content = composeMessage(id,main.querySelector<HTMLTextAreaElement>('#message-input')!.value);
  if (!content) return;
  if (detail.project) {
    // 项目群里说的话直接交给主脑；群里只看主脑和成员的进展摘要。
    const brain = detail.project_agent_chats.find(chat => isBrain(chat.agent_id));
    if (!brain) { toast(`项目里还没有能当${ld(1, 1)}的成员`, true); return; }
    if (content !== attachmentText(content)) { toast(`附件请到${ld(1, 1)}会话里发`, true); return; }
    const agent = baseAgent(brain.agent_id);
    if (runtimes[agent]?.connection !== 'connected') { toast(`请先连接${globalMember(agent).name}`, true); return; }
    sending = true; updateRuntimeControls();
    try {
      const messageId = crypto.randomUUID();
      if (busyIn(runtimes[agent], brain.conversation_id)) {
        if (NATIVE_STEER.has(agent)) await invoke('steer_agent_message', { agentId: agent, conversationId: brain.conversation_id, messageId, content });
        else if (await interruptReply(agent, brain.conversation_id)) await invoke<RunRecord>(`send_${harnessKey(agent)}_message`, { conversationId: brain.conversation_id, messageId, content });
        else return;
      } else await invoke<RunRecord>(`send_${harnessKey(agent)}_message`, { conversationId: brain.conversation_id, messageId, content });
      const input = main.querySelector<HTMLTextAreaElement>('#message-input');
      if (input && input.value.trim() === content) { input.value = ''; resizeComposer(input); }
      if (readDraft(id).trim() === content) localStorage.removeItem(draftKey(id));
      await selectProjectModule(id, brain.agent_id);
    } catch (error) { toast(errorText(error), true); }
    finally { sending = false; updateRuntimeControls(); }
    return;
  }
  const { participants, rounds } = groupOptions();
  if (participants.length < 2 || participants.some(id => runtimes[id].connection !== 'connected' || busyIn(runtimes[id], selectedId))) { toast('请先连接二至五位参与成员，并等待当前回复或项目任务完成', true); return; }
  if (!pendingDiscussion || pendingDiscussion.conversationId !== id || pendingDiscussion.content !== content || pendingDiscussion.rounds !== rounds || JSON.stringify(pendingDiscussion.participants) !== JSON.stringify(participants)) pendingDiscussion = { conversationId: id, messageId: crypto.randomUUID(), content, participants, rounds };
  sending = true; updateRuntimeControls();
  try {
    const job = await invoke<Discussion>('start_discussion', pendingDiscussion);
    adoptDiscussion(job); pendingDiscussion = null;
    submittedAttachments(id,content);
    if (readDraft(id).trim() === attachmentText(content)) localStorage.removeItem(draftKey(id));
    await refreshList();
    if (screen === 'chat' && selectedId === id) await selectConversation(id);
  } catch (error) { toast(errorText(error), true); }
  finally { sending = false; updateRuntimeControls(); }
}

async function cancelDiscussion() {
  const job = currentDiscussion();
  if (!job || !discussionBusy(job)) return;
  try { adoptDiscussion(await invoke<Discussion>('cancel_discussion', { id: job.id })); }
  catch (error) { toast(errorText(error), true); }
}

/// 团队消息几百上千条时一次画完要排版几秒：先画最近一段（和主聊天一样按 HTML 体量），更早的空闲时从近到远补上。
/// 已画出来的永远是按时间排序后的后缀（先画最近一段、之后只追加），第一条已画的之前就是还没补的旧消息。
let teamPending: ProjectTeamMessage[] = [];
let teamBackfillHost: HTMLElement | null = null;
let teamBackfillTimer = 0;
const teamKey = (node: HTMLElement) => [Number(node.dataset.timelineAt), Number(node.dataset.timelineOrder)] as const;
const teamBefore = (a: readonly [number, number], b: readonly [number, number]) => a[0] < b[0] || (a[0] === b[0] && a[1] < b[1]);

function teamHtml(message: ProjectTeamMessage) {
  return projectTeamMessageHtml(message, escape, id => member(id).name, id => avatar(member(id)), ownFace());
}

/// 补一批旧的（最新的旧消息先补）：每条按 (timelineAt, order) 二分插到该在的位置，保持离底部的距离，人看着的地方不动。
const TEAM_BACKFILL_BATCH = 14_000;
function teamBackfillStep(host: HTMLElement): boolean {
  if (!host.isConnected || teamBackfillHost !== host || !teamPending.length) return false;
  const batch: { message: ProjectTeamMessage; node: HTMLElement }[] = [];
  const template = document.createElement('template');
  // 补的批比先画的那批小：手机上每批插入加排版要控制在一两帧里，不然翻页、点按会卡一下。
  for (let budget = TEAM_BACKFILL_BATCH; teamPending.length && budget > 0;) {
    const message = teamPending.pop()!;
    const html = teamHtml(message);
    template.innerHTML = html;
    const node = template.content.firstElementChild as HTMLElement;
    batch.push({ message, node });
    budget -= html.length;
  }
  const entries = [...host.children].filter((node): node is HTMLElement => node instanceof HTMLElement && !!node.dataset.timelineAt);
  const anchor = entries[entries.length - 1], before = anchor?.getBoundingClientRect().top ?? 0;
  for (const { message, node } of batch) {
    const key = teamKey(node);
    let low = 0, high = entries.length;
    while (low < high) { const mid = (low + high) >> 1; if (teamBefore(teamKey(entries[mid]), key)) low = mid + 1; else high = mid; }
    host.insertBefore(node, entries[low] ?? null);
    entries.splice(low, 0, node);
    node.dataset.content = message.content;
    node.dataset.backfill = '';
  }
  holdAnchor(host, anchor, before);
  return teamPending.length > 0;
}

function scheduleTeamBackfill(host: HTMLElement) {
  if (teamBackfillHost === host && teamBackfillTimer) return;
  teamBackfillHost = host;
  window.clearTimeout(teamBackfillTimer);
  // 先画的还没一屏高时立刻补到满，免得上面空一块；其余等换页动画放完、浏览器空闲时再补。
  while (teamPending.length && host.scrollHeight <= host.clientHeight + 40 && teamBackfillStep(host));
  if (!teamPending.length) { teamBackfillTimer = 0; return; }
  // 批与批之间留出空隙：每批都要把整列重排一遍，背靠背地补会让翻页、点按一直排在后面。
  const later = () => requestIdleCallback(() => { if (teamBackfillStep(host)) window.setTimeout(later, 120); else teamBackfillTimer = 0; }, { timeout: 400 });
  teamBackfillTimer = window.setTimeout(later, 560);
}

function syncProjectTeamTimeline() {
  if (!detail?.project || activeProjectAgent()) return;
  const host = main.querySelector<HTMLElement>('#messages');
  if (!host) return;
  const follow = host.scrollHeight - host.scrollTop - host.clientHeight < 100;
  const previousTop = host.scrollTop;
  // 恢复协作时补充的需求同时存为聊天消息和团队消息（source_message_id 指向前者），聊天里已显示就不再重复画。
  const shown = new Set(detail.messages.map(message => message.id));
  const known = new Map<string, HTMLElement>();
  for (const node of host.querySelectorAll<HTMLElement>('[data-team-message-id]')) known.set(node.dataset.teamMessageId!, node);
  const all = projectTeamMessages(selectedId, detail.project_team_messages || []).filter(message => !(message.kind === 'user' && message.source_message_id && shown.has(message.source_message_id)));
  const htmls = new Map<string, string>();
  let firstShown = all.findIndex(message => known.has(message.id));
  if (firstShown === -1) {
    // 一条还没画：从最新的往前数，凑够一批的体量就停，更早的留给空闲补。
    firstShown = all.length;
    for (let budget = MESSAGE_BATCH; firstShown > 0 && budget > 0;) { const html = teamHtml(all[--firstShown]); htmls.set(all[firstShown].id, html); budget -= html.length; }
  }
  teamPending = all.slice(0, firstShown);
  let welcome = host.querySelector('.welcome');
  // 新消息攒成一整段一次插入（几百条逐条 insertAdjacentHTML 手机上光插入就几百毫秒）；已有的、内容变了的才就地换。
  const added: { id: string; html: string; paint: string }[] = [];
  for (const message of all.slice(firstShown)) {
    const old = known.get(message.id);
    const paint = message.content;
    if (old?.dataset.content === paint) continue;
    const html = htmls.get(message.id) ?? teamHtml(message);
    welcome?.remove(); welcome = null;
    if (!old) { added.push({ id: message.id, html, paint }); continue; }
    old.insertAdjacentHTML('afterend', html);
    const fresh = old.nextElementSibling as HTMLElement;
    old.remove();
    fresh.dataset.content = paint;
  }
  if (added.length) {
    host.insertAdjacentHTML('beforeend', added.map(item => item.html).join(''));
    const inserted = [...host.children].slice(-added.length) as HTMLElement[];
    inserted.forEach((node, index) => { node.dataset.content = added[index].paint; });
  }
  const entries = [...host.children].filter((node): node is HTMLElement => node instanceof HTMLElement && !!node.dataset.timelineAt);
  const ordered = [...entries].sort((a, b) => Number(a.dataset.timelineAt) - Number(b.dataset.timelineAt) || Number(a.dataset.timelineOrder) - Number(b.dataset.timelineOrder));
  if (ordered.some((node, index) => node !== entries[index])) for (const node of ordered) host.append(node);
  if (follow) host.scrollTop = host.scrollHeight; else host.scrollTop = previousTop;
  if (teamPending.length) scheduleTeamBackfill(host); else if (teamBackfillHost === host) { window.clearTimeout(teamBackfillTimer); teamBackfillTimer = 0; }
}

function updateProjectControls() {
  if (screen !== 'chat' || !detail || detail.conversation.id !== selectedId) return;
  if ((activeProjectModule === 'inquiries' || activeProjectModule === 'brain-jobs') && detail.project) return;
  if (activeProjectAgent()) { updateRuntimeControls(); return; }
  const bind = main.querySelector<HTMLButtonElement>('#bind-project');
  const projectMembers = detail.conversation.members.filter(agent => ['codex-win', 'hermes-win', 'dsh-win', 'claude-win', 'opencode-win', 'antigravity-win'].includes(agent));
  // 一位成员也能做项目：同一成员多开的会话就是多位成员。
  const eligible = detail.conversation.kind === 'group' && projectMembers.length >= 1;
  if (bind) { bind.disabled = !eligible || discussionBusy(currentDiscussion()) || detail.conversation.archived; bind.textContent = detail.project ? '更换项目目录' : '选择项目目录'; }
  const connect = main.querySelector<HTMLButtonElement>('#connect-project-members');
  if (connect) {
    const members = detail.conversation.members.filter(agent => agent !== 'albion-wsl');
    const ready = members.length > 0 && members.every(agent => runtimes[agent]?.connection === 'connected');
    connect.hidden = !detail.project;
    connect.disabled = !detail.project || groupConnecting || discussionBusy(currentDiscussion()) || detail.conversation.archived || ready;
    connect.textContent = groupConnecting ? '正在连接成员…' : ready ? '成员都已连接' : '连接项目成员';
    connect.classList.toggle('ready', ready);
  }
  const title = main.querySelector('#project-title');
  if (title) title.textContent = detail.project ? detail.project.name : eligible ? '还没绑定项目目录' : '项目协作至少需要一位 Windows 成员';
  if (title instanceof HTMLElement) title.title = detail.project ? `项目目录：${detail.project.root.replace(/^\\\\\?\\/, '')}` : '';
  const controls = main.querySelector('#project-controls');
  controls?.classList.toggle('bound', !!detail.project);
  // 绑好了、成员都连着就整条收起（换目录、开发摘要在「···」会话设置里）；有成员没连上才露出来。
  controls?.classList.toggle('quiet', !!detail.project && !!connect?.classList.contains('ready') && !groupConnecting);
  const share = main.querySelector<HTMLButtonElement>('#share-project-summary');
  if (share) {
    const project = detail.project;
    const enabled = !!project?.summary_enabled;
    share.hidden = !project;
    share.textContent = enabled ? '开发摘要：已共享' : '开发摘要：未共享';
    share.setAttribute('aria-pressed', enabled ? 'true' : 'false');
    // 任意项目有共享请求在途时都禁用：跨项目点击会覆盖 pending 对象，无法安全回滚。
    share.disabled = !!pendingSummary;
    const companion = member('albion-wsl').name;
    share.title = enabled ? `停止把该项目的开发摘要共享给${companion}（只影响该项目）` : `把该项目的开发摘要共享给${companion}（只影响该项目，从之后的消息开始生效）`;
  }
  const messages = main.querySelector('#messages');
  if (!messages) return;
  syncProjectTeamTimeline();
}

async function showProjectBinding() {
  if (!detail) return;
  try { await bindingDialog(detail.conversation, detail.project, { ...pickerHost, modal, open: openModal, coordinator: detail.project_coordinator || null, saved: async id => { if (selectedId === id && screen === 'chat') await selectConversation(id); toast('项目绑定已更新'); } }); }
  catch (error) { toast(errorText(error), true); }
}

const pickerHost = { escape, name: (id: string) => member(id).name, avatar: (id: string) => avatar(member(id)), connect: (id: string) => connectAgent(id), globalName: (id: string) => globalMember(id).name };

// 共享开关按项目范围生效：同一个项目在其他房间显示同一标记，不同项目之间互不覆盖。
async function toggleProjectSummary() {
  if (screen !== 'chat' || !detail || detail.conversation.id !== selectedId) return;
  const project = detail.project;
  if (!project) return;
  // 同一时刻只允许一个共享开关在途：跨项目的点击直接忽略，pending 对象不会被覆盖。
  if (pendingSummary) return;
  const projectId = project.id;
  const enabled = !project.summary_enabled;
  pendingSummary = { projectId, enabled };
  updateProjectControls();
  try {
    const saved = await invoke<Project>('set_project_summary', { projectId, enabled });
    // 响应可能晚于会话切换：只要当前房间仍绑定同一个项目就接受（也可以切到另一个绑定同项目的房间）。
    if (detail?.project?.id === saved.id) detail.project = saved;
    toast(enabled ? `该项目开发摘要已共享给${member('albion-wsl').name} · 从之后的消息开始生效` : '该项目开发摘要已停止共享');
  } catch (error) { toast(errorText(error), true); }
  finally {
    if (pendingSummary?.projectId === projectId) pendingSummary = null;
    updateProjectControls();
  }
}

function renderChat() {
  disposeProjectTranscript();
  enterView(`chat|${selectedId}|${activeProjectModule}`);
  if (detail?.project && activeProjectModule === 'inquiries') { renderProjectInquiries(); void refreshInquiries(selectedId); return; }
  if (detail?.project && activeProjectModule === 'brain-jobs') { renderBrainJobs(true); void refreshBrainJobs(selectedId); return; }
  const agentId = activeProjectAgent();
  if (agentId) {
    renderProjectAgentRoom(agentId);
    return;
  }
  renderConversationChat();
}

function currentChatQuestions():ChatQuestion[] {
  const agent=activeProjectAgent();
  const privateQuestions=agent ? projectAgentChatDetails.get(projectChatFor(agent)?.conversation_id||'')?.chat_questions || [] : detail?.conversation.kind==='direct' ? detail.chat_questions || [] : [];
  return privateQuestions;
}
function syncChatQuestions() {
  const questions=currentChatQuestions();
  for(const question of questions) {
    const row=main.querySelector<HTMLElement>(`[data-message-id="${question.message_id}"]`);
    if(!row)continue;
    let slot=row.querySelector<HTMLElement>('.chat-question-slot');
    if(!slot){slot=document.createElement('div');slot.className='chat-question-slot';row.append(slot);}
    const html=questions.filter(q=>q.message_id===question.message_id).map(q=>questionCard(q,escape)).join('');
    if(slot.innerHTML!==html)slot.innerHTML=html;
    if(question.status==='pending'&&question.mode==='native'){const bubble=row.querySelector<HTMLElement>('.bubble');if(bubble?.textContent==='正在等待回复…')bubble.hidden=true;}
  }
  const waiting=questions.some(q=>q.status==='pending');
  const note=main.querySelector<HTMLElement>('#runtime-note,.project-chat-settings-note');
  if(waiting&&note)note.textContent='等待你的回答 · 点击问题下的“回答”选择选项或输入内容';
  if(!waiting&&note?.textContent?.startsWith('等待你的回答'))note.textContent=questions.some(q=>q.delivery==='queued')?'回答已保存 · 等待成员继续':'会话就绪 · 问答已接通';
}
main.addEventListener('click',event=>{
  const button=(event.target as HTMLElement).closest<HTMLButtonElement>('[data-answer-chat-question],[data-cancel-chat-question]');
  if(!button)return;
  const id=button.dataset.answerChatQuestion||button.dataset.cancelChatQuestion!;
  const question=currentChatQuestions().find(q=>q.id===id);if(!question)return;
  if(button.dataset.cancelChatQuestion){void invoke('cancel_chat_question',{conversationId:question.conversation_id,questionId:id}).then(()=>refreshQuestionState()).catch(error=>toast(errorText(error),true));return;}
  void answerDialog(question,{modal,escape,open:openModal,name:id=>member(id).name,saved:refreshQuestionState});
});
let questionRefreshBusy=false;
let questionsFetched={id:'',at:0};
async function refreshQuestionState() {
  if(questionRefreshBusy)return;questionRefreshBusy=true;
  try {
    const result=await invoke<PendingChatQuestion[]|null>('pending_chat_questions');
    const latest=Array.isArray(result)?result:[];
    const changed=JSON.stringify(latest)!==JSON.stringify(pendingQuestions);pendingQuestions=latest;
    if(changed)renderList();
    const unseen=latest.find(q=>!noticedQuestions.has(q.id));
    if(unseen){noticedQuestions.add(unseen.id);toast(`${member(unseen.agent_id).name} 等待你的回答；请打开对应会话点击“回答”`);}
    let notice=document.querySelector<HTMLButtonElement>('#question-notice');
    if(latest.length&&!notice){notice=document.createElement('button');notice.id='question-notice';notice.className='question-notice';document.querySelector('.sidebar')!.append(notice);notice.addEventListener('click',()=>{const q=pendingQuestions[0];if(q)void(q.group_id?selectProjectModule(q.group_id,q.agent_id):selectConversation(q.conversation_id));});}
    if(notice){notice.hidden=!latest.length;notice.textContent=latest.length?`${member(latest[0].agent_id).name} 等待回答 · ${latest.length}`:'';}
    if(screen==='chat'&&detail) {
      const agent=activeProjectAgent(),chat=agent?projectChatFor(agent):null;
      const id=chat?.conversation_id || (detail.conversation.kind==='direct'?detail.conversation.id:null);
      // 整份会话（长会话几百 KB）只为取问答状态：问答列表变了、换了会话、还有没落定的问答、或隔了 30 秒才重取，不是每秒一遍。
      const unsettled=currentChatQuestions().some(q=>q.status==='pending'||q.delivery==='queued');
      if(id&&(changed||unsettled||questionsFetched.id!==id||Date.now()-questionsFetched.at>30_000)){
        questionsFetched={id,at:Date.now()};
        const fresh=await invoke<ConversationDetail>('get_conversation',{id});if(chat)projectAgentChatDetails.set(id,fresh);else if(selectedId===id)detail=fresh;syncChatQuestions();
      }
    }
  }catch{/* A stopped application or an older mock has no question endpoint. */}
  finally{questionRefreshBusy=false;}
}
setInterval(()=>void refreshQuestionState(),1000);

/// 成员面板：从右侧滑出，点面板外任意处或 Esc 收起。项目群在这里配主脑、席位模型与原生会话；
/// 普通群聊在这里增减成员；私聊在这里接原生会话、指定工作文件夹。
function setMembersOpen(open: boolean) {
  if (screen !== 'chat' || !detail || membersOpen === open) return;
  membersOpen = open;
  main.querySelector('.chat-layout')?.classList.toggle('members-open', open);
  const button = main.querySelector<HTMLButtonElement>('#toggle-members');
  if (button) { button.setAttribute('aria-pressed', String(open)); button.title = open ? '收起成员面板' : '展开成员面板'; }
  if (open) void fillMembersPanel();
}
document.addEventListener('pointerdown', event => {
  const target = event.target as Element;
  if (membersOpen && !modal.open && !target.closest('.members-panel, #toggle-members, [data-project-configure], #native-sessions, .toast')) setMembersOpen(false);
}, true);
document.addEventListener('keydown', event => { if (event.key === 'Escape' && membersOpen && !modal.open) setMembersOpen(false); });

async function fillMembersPanel() {
  const body = main.querySelector<HTMLElement>('.members-body');
  if (!body || !detail) return;
  const conversation = detail.conversation;
  if (detail.project) {
    body.innerHTML = '<p class="model-setting-note">正在读取项目成员…</p>';
    const refresh = async () => { projectAgentChatDetails.clear(); await selectConversation(selectedId); await fillMembersPanel(); };
    try { await projectSettings(body, detail, { escape, picker: pickerHost, close: () => setMembersOpen(false), snapshot: id => runtimes[id], name: id => member(id).name, saved: async () => { await refresh(); toast('已保存，下一轮生效'); }, reopen: refresh, reload: reloadAgents, busy: discussionBusy(currentDiscussion()), toast, avatar: id => avatar(globalMember(id), '', false), renamed: (seat, label) => { for (const chat of detail?.project_agent_chats || []) if (chat.agent_id === seat) chat.name = label; if (detail) projectRoomsByGroup.set(detail.conversation.id, detail.project_agent_chats); renderList(); toast(`已改名为「${label}」`); }, globalName: id => globalMember(id).name }); }
    catch (error) { body.innerHTML = `<p class="model-setting-note">读取失败：${escape(errorText(error))}</p>`; }
    return;
  }
  if (conversation.kind === 'group') {
    body.innerHTML = `<form id="members-form" class="panel-form"><div class="member-options">${memberOptions(conversation.members, 'checkbox')}</div><p class="form-error" role="alert"></p><div class="panel-footer"><span>至少保留一位成员</span><button class="primary">保存成员</button></div></form>`;
    const form = body.querySelector<HTMLFormElement>('#members-form')!;
    form.addEventListener('submit', async event => {
      event.preventDefault(); const button = form.querySelector<HTMLButtonElement>('button.primary')!; button.disabled = true;
      try {
        await invoke('update_group_members', { id: conversation.id, members: new FormData(form).getAll('member').map(String) });
        await refreshList(); await selectConversation(conversation.id); await fillMembersPanel(); toast('群聊成员已更新');
      } catch (error) { form.querySelector('.form-error')!.textContent = errorText(error); button.disabled = false; }
    });
    return;
  }
  const agent = member(conversation.members[0]);
  const session = detail.sessions.find(item => item.agent_id === agent.id);
  body.innerHTML = `<div class="member-card">${avatar(agent)}<div><strong>${escape(agent.name)}</strong><span>${escape(agent.subtitle)}</span><small>${escape(agent.location)}</small></div></div><section class="panel-block"><h3>原生会话</h3><div class="native-session-list"></div></section>${agent.id === 'albion-wsl' ? '' : `<section class="panel-block"><h3>工作文件夹</h3><form id="cwd-form" class="cwd-form"><div class="folder-field"><input name="cwd" value="${escape(session?.native_cwd || '')}" placeholder="未指定 · 用同席默认工作文件夹" spellcheck="false" aria-label="工作文件夹">${folderButton('选择工作文件夹')}</div><div class="panel-footer"><button type="button" class="secondary" data-cwd-reset>恢复默认</button><button class="primary">保存</button></div></form><small class="members-note">换文件夹后，下一条消息在新文件夹里开新会话，旧会话可从上面接回。</small></section>`}`;
  void showNativeSessions(agent.id, body);
  const form = body.querySelector<HTMLFormElement>('#cwd-form');
  const saveCwd = async (cwd: string | null) => {
    try {
      const saved = await invoke<ConversationDetail>('set_session_cwd', { conversationId: conversation.id, agentId: agent.id, cwd });
      if (detail?.conversation.id === saved.conversation.id) detail.sessions = saved.sessions;
      await fillMembersPanel(); toast(cwd ? '工作文件夹已保存，下一条消息生效' : '已恢复默认工作文件夹');
    } catch (error) { toast(errorText(error), true); }
  };
  form?.addEventListener('submit', event => { event.preventDefault(); void saveCwd(new FormData(form).get('cwd')!.toString().trim() || null); });
  form?.querySelector('[data-cwd-reset]')!.addEventListener('click', () => void saveCwd(null));
}

function renderProjectAgentRoom(agentId: string) {
  if (!detail) return;
  const agent = member(agentId);
  const chat = projectChatFor(agentId);
  if (!chat) return;
  main.innerHTML = projectAgentPage(agent.name, avatar(agent), detail.project?.name || detail.conversation.title, agentId, chat.conversation_id, escape);
  main.querySelector('#project-team-return')?.addEventListener('click', () => void selectProjectModule(detail!.conversation.id, 'team'));
  main.querySelector('#connect-project-agent')?.addEventListener('click', () => void connectAgent(agentId));
  const host = main.querySelector<HTMLElement>('.project-agent-chat')!;
  void loadProjectAgentChat(host, agentId);
  updateRuntimeControls();
}

function renderConversationChat() {
  if (!detail) {
    const companion = member('albion-wsl');
    main.innerHTML = `<div class="no-selection">${portrait(companion) ? `<div class="albion-hero" style="background-image:url('${portrait(companion)}')" aria-hidden="true"></div>` : ''}<h1>选一个会话，或者新开一个。</h1><button class="primary" id="empty-new">${icon('plus')}新建会话</button></div>`;
    main.querySelector('#empty-new')!.addEventListener('click', () => showCreate());
    return;
  }
  const conversation = detail.conversation;
  // 同一会话重画（例如回复结束后重新载入）时，翻到上面在看的就留在原处，不拉回底部。
  const previous = main.querySelector<HTMLElement>('#messages');
  // 只认用户自己往上翻过（listPaused）：消息高度还在按估计值排时，「离底部远」不代表人在看上面。
  const keepTop = previous && shownConversation === conversation.id && listPaused ? previous.scrollTop : null;
  const roster = conversation.members.map(member);
  const isGroup = conversation.kind === 'group';
  const directAgent = conversation.kind === 'direct' ? roster[0] : null;
  const isNative = nativeChat();
  const key = harnessKey();
  // 回复中途的插话跟着那条回复显示，不再按自己的时间单独排。
  const steered = new Set([...detail.messages.map(message => message.thought), ...Object.values(runtimes).flatMap(snapshot => runsOf(snapshot).map(run => run.thought))].flatMap(steerIds));
  const shownMessages = detail.messages.filter(message => !steered.has(message.id));
  // 要贴底时先只画最后一小段，更早的交给 backfillMessages 等换页动画放完再补；人翻在上面看时整列一次画好，位置才对得上。
  const { split, html: tailHtml } = renderTail(shownMessages, shownMessages.length, keepTop === null ? messageBatch() : Infinity, !isGroup);
  const dateDivider = detail.messages.length ? `<div class="date-divider">${date(detail.messages[0].created_at)}</div>` : '';
  const name = directAgent?.name || '';
  // 空会话里让角色当主角：私聊用成员自己的立绘，其余用陪伴的。
  const face = directAgent && portrait(directAgent) ? portrait(directAgent) : portrait(member('albion-wsl'));
  // 同一会话重画时成员面板原样留着（正在填的表单不丢）；换会话就收起。
  if (shownConversation !== conversation.id) membersOpen = false;
  const keptPanel = membersOpen ? main.querySelector('.members-panel') : null;
  // 「在 CLI 中打开」要在这台电脑上开一个终端窗口：手机上不给这个入口；但会话已经交给 CLI 时
  // 还要能「收回到同席」（那是结束那个窗口，手机上也用得着，否则这条会话就发不出消息了）。
  // 「打开客户端」同理要开本机程序，手机上一直不给。
  main.innerHTML = `<header class="chat-header"><div class="chat-heading">${directAgent ? avatar(directAgent) : avatarPicker(`conversation:${conversation.id}`, groupFace(conversation.id, '', conversation.members), '换群聊头像')}<div><h1>${escape(conversation.title)}<span class="connection-badge"><span class="status-dot muted"></span></span></h1><p>${escape(directAgent ? directAgent.subtitle : detail.project ? `项目群 · ${detail.project_agent_chats.filter(chat => !isBrain(chat.agent_id)).length} 个成员会话` : `${roster.length} 位成员 · 群聊讨论`)}${conversation.archived ? ' · 已归档' : ''}</p></div></div><div class="header-actions">${conversation.kind === 'direct' ? `<button id="native-sessions" class="icon-button" title="原生会话：查看该成员自己的历史会话（只读，不会改动它）" aria-label="原生会话">${icon('history')}</button>` : ''}${isNative && key !== 'albion' ? `<button id="open-cli" type="button" class="icon-button" title="在 CLI 中打开：在新终端里用 ${escape(name)} 自己的 CLI 续上这条原生会话" aria-label="在 CLI 中打开">${icon('terminal')}</button>` : ''}${conversation.kind === 'direct' && !isRemote && clientAgents.includes(conversation.members[0]) ? `<button id="open-client" class="icon-button" title="打开这位成员自己的客户端" aria-label="打开客户端">${icon('external')}</button>` : ''}<button id="toggle-members" class="member-stack" aria-pressed="${membersOpen}" title="${membersOpen ? '收起成员面板' : '展开成员面板'}">${roster.slice(0, 5).map(agent => `<span class="stack-item" data-stack-agent="${escape(agent.id)}">${avatar(agent)}<i class="stack-dot"></i></span>`).join('')}${icon('panel', 'stack-toggle')}</button><button id="conversation-menu" class="icon-button" aria-label="会话操作" title="会话操作">${icon('more')}</button></div></header>
    <div class="chat-layout${membersOpen ? ' members-open' : ''}"><section class="chat-content"><div class="milestone-note"${detail.project ? ' hidden' : ''}><span class="status-dot" aria-hidden="true"></span><span id="runtime-note">四位成员真实接入，私聊与群聊使用独立上下文。</span>${isNative ? `<button id="connect-${key}" class="secondary">连接 ${escape(name)}</button>` : ''}</div>
      ${isGroup ? '<div id="project-controls" class="project-controls"><div class="project-entry-copy"><strong id="project-title">还没绑定项目目录</strong></div><div class="project-entry-actions"><button id="bind-project" type="button" class="secondary">选择项目目录</button><button data-project-configure class="secondary">成员与会话</button><button id="connect-project-members" type="button" class="secondary" hidden>连接项目成员</button><button id="share-project-summary" type="button" class="text-button" aria-pressed="false" hidden>开发摘要：未共享</button></div></div>' : ''}<div id="messages" class="messages${isGroup ? '' : ' direct'}" aria-label="聊天消息">
      ${detail.messages.length ? `${split ? '' : dateDivider}${tailHtml}` : `<div class="welcome">${face ? `<div class="albion-hero small" style="background-image:url('${face}')" aria-hidden="true"></div>` : ''}<h2>${directAgent ? (directAgent.id === 'albion-wsl' ? '聊聊今天吧。' : `和 ${escape(directAgent.name)} 说点什么。`) : detail.project ? '说说这次要做什么。' : '抛个问题，大家一起想。'}</h2>${directAgent?.id === 'albion-wsl' ? `<div class="suggestions">${['记录今天的开发进展', '聊聊今天发生的事情'].map(text => `<button data-suggestion="${escape(text)}">${escape(text)}${icon('arrow')}</button>`).join('')}</div>` : ''}</div>`}
      </div>
      <form id="composer" class="composer">${composerResizerHtml}<span class="hud-grip" data-hud-grip title="按住拖动 HUD" aria-hidden="true">⠿</span><div class="composer-top"><span>${conversation.archived ? '会话已归档' : isNative ? `${name} 私聊 · 原生工具已接入` : detail.project ? '项目群聊 · 讨论与开发共用同一空间' : '群聊讨论'}</span><span>${roster.map(agent => escape(agent.name)).join(' · ')}</span></div><textarea id="message-input" maxlength="16000" rows="1" aria-label="消息内容" placeholder="${conversation.archived ? '恢复会话后，可以继续记录。' : detail.project ? '描述目标、讨论方案，或让项目组推进实现…' : '写下你的需求、问题，或今天的想法…'}" ${conversation.archived ? 'disabled' : ''}></textarea><div class="composer-bottom"><div class="chat-tools" id="chat-tools"><button type="button" class="tool-chip" id="live-summary" data-tool-toggle="live-settings" aria-expanded="false" title="模型与思考强度"></button>${isGroup ? '<button type="button" class="tool-chip" id="discussion-summary" data-tool-toggle="discussion-controls" aria-expanded="false" title="参与讨论的成员与轮次"></button>' : ''}<div id="live-settings" class="live-settings tool-pop" aria-label="当前会话模型与思考强度"></div>${isGroup ? '<div id="discussion-controls" class="discussion-controls tool-pop" aria-label="群聊设置"></div>' : ''}</div><div class="composer-actions"><button id="hud-model" type="button" class="icon-button" title="模型与思考强度" aria-label="模型与思考强度">⌄</button><button id="hud-exit" data-hud-exit type="button" class="icon-button" aria-label="退出 HUD" title="退出 HUD（回到主窗口）">×</button>${isNative ? `<button id="cancel-${key}" type="button" class="secondary stop-reply" hidden title="停止当前回复（Esc）"><span class="stop-glyph" aria-hidden="true"></span>停止</button>` : `<button id="cancel-discussion" type="button" class="secondary" hidden>停止讨论</button>`}<button id="save-message" type="button" class="secondary" ${conversation.archived ? 'disabled' : ''}>保存草稿</button>${isNative ? `<button id="send-${key}" class="primary" disabled>发送给 ${escape(name)}${icon('arrow')}</button>` : `<button id="send-discussion" class="primary" disabled>${detail.project ? '发送给项目组' : '开始群聊'}${icon('arrow')}</button>`}</div></div></form>
      <footer class="chat-footer">本地保存，独立会话。你的私聊不会自动进入群聊。</footer>
    </section><aside class="members-panel" aria-label="成员面板"><div class="panel-title"><span>${detail.project ? '项目成员与会话' : isGroup ? '群聊成员' : '会话与工作区'}</span><button type="button" class="icon-button" id="close-members" aria-label="收起成员面板" title="收起（Esc）">${icon('close')}</button></div><div class="members-body"></div></aside></div>`;
  if (keptPanel) main.querySelector('.members-panel')!.replaceWith(keptPanel); else if (membersOpen) void fillMembersPanel();
  renderDiscussionControls();
  wireAvatarEdit();
  main.querySelector('[data-project-configure]')?.addEventListener('click', () => setMembersOpen(true));
  main.querySelector('#bind-project')?.addEventListener('click', () => void showProjectBinding());
  main.querySelector('#connect-project-members')?.addEventListener('click', () => void connectProjectMembers());
  main.querySelector('#share-project-summary')?.addEventListener('click', () => void toggleProjectSummary());
  main.querySelector('#cancel-discussion')?.addEventListener('click', () => void cancelDiscussion());
  // HUD 里模型/强度收成一个小小的 ⌄（像 Hermes 那样），点开仍是同一套设置。
  main.querySelector('#hud-model')?.addEventListener('click', () => showModelSettings());
  main.querySelector('#native-sessions')?.addEventListener('click', () => setMembersOpen(true));
  main.querySelector('#open-client')?.addEventListener('click', () => void openClient(conversation.members[0]));
  document.querySelector('#conversation-menu')!.addEventListener('click', () => showConversationActions());
  const heading = document.querySelector<HTMLElement>('.chat-heading h1');
  if (heading && !conversation.archived) {
    heading.title = '双击重命名';
    heading.addEventListener('dblclick', () => startInlineRename(conversation.id, heading));
  }
  wireToolChips();
  main.querySelector('#toggle-members')?.addEventListener('click', () => setMembersOpen(!membersOpen));
  if (!keptPanel) main.querySelector('#close-members')?.addEventListener('click', () => setMembersOpen(false));
  main.querySelector(`#connect-${key}`)?.addEventListener('click', () => void connectAgent());
  main.querySelector(`#cancel-${key}`)?.addEventListener('click', () => void cancelNative());
  main.querySelector('#open-cli')?.addEventListener('click', () => void openInCli(currentAgentId(), conversation.id));
  main.querySelector('#save-message')!.addEventListener('click', () => void saveMessage());
  const input = document.querySelector<HTMLTextAreaElement>('#message-input')!;
  mountAttachments(input,conversation.id,escape,message=>toast(message,true));
  input.value = readDraft(conversation.id);
  input.addEventListener('input', () => localStorage.setItem(draftKey(conversation.id), input.value));
  const submit = () => isGroup ? sendGroupMessage() : nativeChat() && currentRuntime().connection === 'connected' ? sendNative() : saveMessage();
  // IME confirmation must never send: track composition state for this textarea only.
  let composing = false;
  let composeGuardUntil = 0;
  input.addEventListener('compositionstart', () => { composing = true; });
  input.addEventListener('compositionend', () => { composing = false; composeGuardUntil = Date.now() + 50; });
  input.addEventListener('keydown', event => {
    // 像各 CLI 一样，回复进行中按 Esc 停止当前回复。
    if (event.key === 'Escape' && nativeChat() && runBusy() && !composing) { event.preventDefault(); void cancelNative(); return; }
    if (event.key !== 'Enter') return;
    if (event.isComposing || event.keyCode === 229 || composing || Date.now() < composeGuardUntil) return;
    if (event.ctrlKey || event.altKey || event.metaKey || event.shiftKey) return;
    event.preventDefault();
    void submit();
  });
  document.querySelector('#composer')!.addEventListener('submit', event => { event.preventDefault(); void submit(); });
  document.querySelectorAll<HTMLButtonElement>('[data-suggestion]').forEach(button => button.addEventListener('click', () => { input.value = button.dataset.suggestion!; localStorage.setItem(draftKey(conversation.id), input.value); input.focus(); }));
  const messages = main.querySelector<HTMLElement>('#messages');
  if (messages) { backfillMessages(messages, shownMessages.slice(0, split), dateDivider, !isGroup); restoreOpenedDetails(messages); }
  if (messages && keepTop !== null) messages.scrollTop = keepTop; else { listPaused = false; pinToBottom(messages); }
  listTop = messages?.scrollTop ?? 0;
  shownConversation = conversation.id;
  resizeComposer(input);
  updateRuntimeControls();
}

async function saveMessage() {
  if (!detail || sending || detail.conversation.archived) return;
  const input = document.querySelector<HTMLTextAreaElement>('#message-input')!;
  if(attachmentsBusy(detail.conversation.id)){toast('附件正在保存，请稍后发送',true);return;}
  const content = composeMessage(detail.conversation.id,input.value);
  if (!content) { input.focus(); return; }
  const id = detail.conversation.id;
  if (!pendingSave || pendingSave.conversationId !== id || pendingSave.content !== content) pendingSave = { conversationId: id, messageId: crypto.randomUUID(), content };
  const request = pendingSave;
  const button = document.querySelector<HTMLButtonElement>('#save-message')!;
  sending = true; button.disabled = true; button.textContent = '保存中…';
  try {
    await invoke<Message>('save_local_message', { ...request });
    pendingSave = null;
    submittedAttachments(id,content);
    // A switch during persistence must not clear another room's text or repaint it.
    if (readDraft(id).trim() === attachmentText(content)) localStorage.removeItem(draftKey(id));
    await refreshList();
    if (selectedId === id && screen === 'chat') await selectConversation(id);
    toast('草稿已保存到本机，尚未发送给成员');
  } catch (error) { toast(errorText(error), true); }
  finally {
    sending = false;
    if (button.isConnected) { button.disabled = false; button.innerHTML = `保存草稿${icon('arrow')}`; }
  }
}

/// 能一键打开的客户端：Hermes 桌面端、codex / claude 命令行、DSH 网页端（陪伴没有客户端）。
const clientAgents = ['hermes-win', 'codex-win', 'dsh-win', 'claude-win'];

/// 打开成员自己的客户端。
async function openClient(agentId: string) {
  const agent = member(agentId);
  const button = main.querySelector<HTMLButtonElement>('#open-client');
  if (button) button.disabled = true;
  try {
    toast(await invoke<string>('open_agent_client', { agentId }));
  } catch (error) {
    toast(`${agent.name}：${errorText(error)}`);
  } finally {
    if (button) button.disabled = false;
  }
}

/// 列出成员自己的历史会话，并允许把某一个接进当前私聊（一次只能挂一处）。
/// 在成员面板里列出这位成员自己的原生会话，点「接入」续在那个会话里；同席聊天记录保留不动。
async function showNativeSessions(agentId: string, panel: HTMLElement) {
  const agent = member(agentId);
  const conversation = detail!.conversation;
  const host = panel.querySelector<HTMLElement>('.native-session-list')!;
  host.innerHTML = '<p class="model-setting-note">正在读取…</p>';

  const render = async () => {
    try {
      const sessions = await invoke<NativeSession[]>('native_sessions', { agentId, conversationId: conversation.id });
      if (!sessions.length) {
        host.innerHTML = '<p class="model-setting-note">这个成员目前没有可列出的历史会话。它自己的会话记录在它那一边，本软件只读不改。</p>';
        return;
      }
      host.innerHTML = sessions.map(session => {
        const when = session.updated_at ? new Date(session.updated_at).toLocaleString('zh-CN', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }) : '时间未知';
        const title = session.title?.trim().replace(/\s+/g, ' ') || '未命名会话';
        const action = session.current
          ? '<span class="native-session-state">当前会话</span>'
          : session.occupied_by
            ? `<span class="native-session-state">已被「${escape(session.occupied_by)}」占用</span>`
            : `<button class="secondary" data-attach="${escape(session.id)}" data-native-cwd="${escape(session.cwd || '')}" data-native-title="${escape(session.title?.trim() || '')}">接入</button>`;
        return `<article class="native-session" data-session-id="${escape(session.id)}" title="${escape(session.id)}"><div class="native-session-main"><strong>${escape(title)}</strong><small>${escape(when)}${session.cwd ? ` · ${escape(session.cwd)}` : ''}</small></div>${action}</article>`;
      }).join('');
    } catch (error) {
      host.innerHTML = `<p class="model-setting-note">读取失败：${escape(errorText(error))} <button type="button" class="text-button" data-native-connect>连接后读取</button></p>`;
      host.querySelector('[data-native-connect]')!.addEventListener('click', async () => { host.innerHTML = '<p class="model-setting-note">正在连接…</p>'; await connectAgent(agentId); await render(); });
    }
  };

  host.addEventListener('click', async event => {
    const button = (event.target as HTMLElement).closest<HTMLButtonElement>('[data-attach]');
    if (!button) return;
    button.disabled = true;
    try {
      const saved = await invoke<ConversationDetail>('attach_native_session', {
        conversationId: conversation.id,
        agentId,
        nativeSessionId: button.dataset.attach,
        nativeCwd: button.dataset.nativeCwd || null,
        title: button.dataset.nativeTitle || null,
      });
      if (detail?.conversation.id === saved.conversation.id) { detail.sessions = saved.sessions; detail.conversation = saved.conversation; }
      await refreshList();
      main.querySelectorAll('.chat-heading h1').forEach(node => { node.textContent = saved.conversation.title; });
      renderLiveSettings(false);
      toast(`已接入，下一条给${agent.name}的消息会续在这个原生会话里`);
      await render();
    } catch (error) {
      button.disabled = false;
      toast(errorText(error), true);
    }
  });

  await render();
}

function openModal(title: string, subtitle: string, body: string) {
  const reopening = modal.open, scroll = modal.scrollTop;
  modal.innerHTML = `<div class="modal-heading"><div><h2>${escape(title)}</h2><p>${escape(subtitle)}</p></div><button id="modal-close" class="icon-button" aria-label="关闭对话框">${icon('close')}</button></div>${body}`;
  modal.querySelector('#modal-close')!.addEventListener('click', () => modal.close());
  if (reopening) { modal.scrollTop = scroll; return; }
  modal.showModal();
}

type AppUpdate = { current: string; version: string; notes: string; url: string };
let appUpdate: AppUpdate | null = null;

/// 启动时和之后每小时悄悄查一次，有新版就点亮版本号；点版本号手动查、有新版弹窗确认更新。
async function checkUpdate(quiet = false) {
  const badge = document.querySelector<HTMLButtonElement>('#app-version')!;
  try {
    appUpdate = await invoke<AppUpdate | null>('check_app_update');
  } catch (error) {
    if (!quiet) toast(errorText(error), true);
    return;
  }
  badge.classList.toggle('has-update', !!appUpdate);
  badge.title = appUpdate ? `有新版 v${appUpdate.version}，点击更新` : '检查更新';
  if (!appUpdate) { if (!quiet) toast('已是最新版本'); return; }
  if (!quiet) openUpdate(appUpdate);
}

function openUpdate(update: AppUpdate) {
  openModal(`更新到 v${update.version}`, `当前 v${update.current}。下载新版、核对校验值后替换并重启同席。`, `<pre class="update-notes">${escape(update.notes || '这一版没有写更新说明。')}</pre><p class="form-error" role="alert"></p><div class="modal-footer"><span>有成员在回复或${ld(1, 1)}的活没结束时不会更新</span><button class="primary" id="apply-update">下载并重启${icon('arrow')}</button></div>`);
  const button = modal.querySelector<HTMLButtonElement>('#apply-update')!;
  button.addEventListener('click', async () => {
    button.disabled = true; button.textContent = '正在下载…';
    try { await invoke('apply_app_update', { update }); } catch (error) {
      modal.querySelector('.form-error')!.textContent = errorText(error);
      button.disabled = false; button.textContent = '重试';
    }
  });
}

function memberOptions(selected: string[], type: 'checkbox' | 'radio') {
  return agents.map(agent => `<label class="member-option"><input type="${type}" name="member" value="${escape(agent.id)}" ${selected.includes(agent.id) ? 'checked' : ''}>${avatar(agent)}<span><strong>${escape(agent.name)}</strong><small>${escape(agent.subtitle)} · ${escape(agent.location)}</small></span></label>`).join('');
}

function renderLiveSettings(force = false) {
  try { renderLiveSettingsInner(force); } finally { paintToolChips(); }
}

/// 模型/思考强度、参与成员/轮次平时收成两颗摘要胶囊，点开才是完整设置（浮层）。
function paintToolChips() {
  const live = main.querySelector<HTMLElement>('#live-settings'), liveChip = main.querySelector<HTMLButtonElement>('#live-summary');
  if (live && liveChip) {
    liveChip.hidden = live.hidden;
    const picked = (selector: string) => live.querySelector<HTMLSelectElement>(selector)?.selectedOptions[0]?.textContent?.trim() || '';
    const model = picked('#live-model').replace(/^默认\s*·\s*/, '默认 · ') || (runtimes[settingsAgentId]?.connection === 'connected' ? '默认模型' : '未连接');
    const effort = picked('#live-effort') || '默认';
    const who = detail?.conversation.kind === 'group' ? `${member(settingsAgentId).name} · ` : '';
    liveChip.innerHTML = `<span class="chip-label">模型</span><span class="chip-value">${escape(`${who}${model.length > 30 ? `${model.slice(0, 29)}…` : model} · ${effort}`)}</span><span class="chip-caret" aria-hidden="true">⌄</span>`;
  }
  const discussion = main.querySelector<HTMLElement>('#discussion-controls'), discussionChip = main.querySelector<HTMLButtonElement>('#discussion-summary');
  if (discussion && discussionChip) {
    discussionChip.hidden = discussion.hidden;
    const count = discussion.querySelectorAll('[data-discussion-member]:checked').length;
    const rounds = discussion.querySelector<HTMLSelectElement>('#discussion-rounds')?.selectedOptions[0]?.textContent?.trim() || '1 轮';
    const live = discussionBusy(currentDiscussion()) ? ' · 讨论中' : '';
    discussionChip.innerHTML = `<span class="chip-label">群聊</span><span class="chip-value">${escape(`${count} 人参与 · ${rounds}${live}`)}</span><span class="chip-caret" aria-hidden="true">⌄</span>`;
  }
}

function renderLiveSettingsInner(force: boolean) {
  const host = main.querySelector<HTMLDivElement>('#live-settings');
  if (!host || !detail) return;
  const conversation = detail.conversation;
  if (conversation.kind === 'group' && detail.project) { host.hidden = true; host.innerHTML = ''; return; }
  host.hidden = false;
  const autoProjectSetting = conversation.kind === 'group' && !!detail.project;
  if (!conversation.members.includes(settingsAgentId)) settingsAgentId = conversation.members[0];
  const autoProjectModel = autoProjectSetting && settingsAgentId === 'codex-win';
  const session = detail.sessions.find(item => item.agent_id === settingsAgentId)!;
  const snapshot = runtimes[settingsAgentId];
  const connected = snapshot?.connection === 'connected';
  const catalog = connected ? snapshot.models : [];
  const signature = JSON.stringify([conversation.id, settingsAgentId, session.model, session.reasoning_effort, session.profile, hermesProfileInfo, catalog, snapshot?.default_model, conversation.archived, autoProjectSetting, autoProjectModel]);
  const status = host.querySelector('#live-setting-status');
  if (status) status.textContent = settingsPending ? '正在保存…' : busyIn(snapshot, conversation.id) ? '下一条生效 · 当前回复保留原参数' : snapshot?.connection === 'connected' ? '切换即保存 · 下一条消息生效' : '切换即保存 · 连接后应用';
  if (!force && (host.dataset.signature === signature || settingsPending || host.contains(document.activeElement))) return;
  host.dataset.signature = signature;
  const selectedModel = session.model || snapshot?.default_model;
  const providers = modelProviders(catalog);
  const providerKey = `${conversation.id}:${settingsAgentId}`;
  const provider = liveProviderSelection[providerKey] || selectedProvider(catalog, session.model || snapshot?.default_model);
  const providerHtml = providers.length > 1 ? `<label><span>提供商</span><select id="live-provider" aria-label="当前会话模型提供商">${providerOptionsHtml(catalog, provider, escape)}</select></label>` : '';
  const modelHtml = `<select id="live-model" aria-label="当前会话模型">${modelOptionsHtml(catalog, provider, session.model, escape, autoProjectModel ? '项目自动选型 · 聊天默认' : `默认${snapshot?.default_model ? ` · ${catalog.find(item => item.id === snapshot.default_model)?.name || snapshot.default_model}` : ''}`)}${session.model && !catalog.some(item => item.id === session.model) ? `<option value="${escape(session.model)}" selected>${escape(modelText(session.model))} · 待验证</option>` : ''}</select>`;
  const efforts = catalog.find(item => item.id === selectedModel)?.efforts || Object.keys(effortLabels);
  // Hermes 每条会话可以各用一个 profile（人格、记忆、模型、会话库各自独立）；没选就跟随 Hermes 卡片上的默认。
  if (settingsAgentId === 'hermes-win' && isTauri() && !hermesProfileInfo) void invoke<{ current: string | null; options: string[] }>('hermes_profiles').then(info => { hermesProfileInfo = info; renderLiveSettings(true); }).catch(() => undefined);
  const profileNames = hermesProfileInfo ? [...new Set([...hermesProfileInfo.options, ...(session.profile ? [session.profile] : [])])] : [];
  const profileHtml = settingsAgentId === 'hermes-win' && hermesProfileInfo ? `<label><span>Hermes profile</span><select id="live-profile" aria-label="这个会话里 Hermes 用的 profile" title="这个会话里 Hermes 用哪个 profile；换了从下一条消息起开新的 Hermes 会话"><option value="">默认${hermesProfileInfo.current ? ` · ${escape(hermesProfileInfo.current)}` : ''}</option>${profileNames.map(name => `<option value="${escape(name)}" ${name === session.profile ? 'selected' : ''}>${escape(name)}</option>`).join('')}</select></label>` : '';
  host.innerHTML = `${conversation.kind === 'group' ? `<label class="live-wide"><span>设置哪位成员</span><select id="live-agent" aria-label="设置成员">${conversation.members.map(id => `<option value="${escape(id)}" ${id === settingsAgentId ? 'selected' : ''}>${escape(member(id).name)}</option>`).join('')}</select></label>` : ''}${providerHtml}<label class="live-model-field${providerHtml ? '' : ' live-wide'}"><span>模型</span>${modelHtml}</label>${profileHtml}<label><span>思考强度</span><select id="live-effort" aria-label="当前会话思考强度"><option value="">${autoProjectSetting ? '自动按任务 · 聊天默认' : '默认'}</option>${efforts.map(effort => `<option value="${escape(effort)}" ${session.reasoning_effort === effort ? 'selected' : ''}>${escape(effortLabels[effort] || effort)}</option>`).join('')}</select></label><div class="live-foot"><span id="live-setting-status" role="status"></span>${connected ? '' : '<button type="button" id="live-connect" class="text-button">连接并读取模型</button>'}<button type="button" id="live-reset" class="text-button">恢复默认</button></div>`;
  host.querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLButtonElement>('input, select, button').forEach(control => { control.disabled = conversation.archived; });
  host.querySelector('#live-agent')?.addEventListener('change', event => { settingsAgentId = (event.target as HTMLSelectElement).value; renderLiveSettings(true); });
  host.querySelector('#live-connect')?.addEventListener('click', async event => {
    // 模型目录要连接该成员才读得到；连上后重渲染，模型下拉就有选项了。
    const button = event.currentTarget as HTMLButtonElement;
    button.disabled = true;
    button.textContent = '连接中…';
    await connectAgent(settingsAgentId);
    renderLiveSettings(true);
  });
  const model = host.querySelector<HTMLInputElement | HTMLSelectElement>('#live-model')!;
  const providerSelect = host.querySelector<HTMLSelectElement>('#live-provider');
  const effort = host.querySelector<HTMLSelectElement>('#live-effort')!;
  const queueSave = () => {
    const id = conversation.id, agentId = settingsAgentId;
    const nextModel = model.value.trim() || null, nextEffort = effort.value || null;
    settingsPending++;
    updateRuntimeControls();
    settingsQueue = settingsQueue.then(async () => {
      let failed = false;
      try {
        const saved = await invoke<ConversationDetail>('set_session_settings', { id, agentId: baseAgent(agentId), model: nextModel, reasoningEffort: nextEffort });
        if (detail?.conversation.id === id) detail.sessions = saved.sessions;
      } catch (error) { failed = true; toast(errorText(error), true); }
      finally {
        settingsPending--;
        if (!settingsPending && selectedId === id && screen === 'chat') renderLiveSettings(failed);
        updateRuntimeControls();
      }
    });
  };
  model.addEventListener('change', () => {
    if (model.value) liveProviderSelection[providerKey] = selectedProvider(catalog, model.value);
    const available = catalog.find(item => item.id === (model.value || snapshot?.default_model))?.efforts || Object.keys(effortLabels);
    const prior = effort.value;
    effort.innerHTML = `<option value="">默认</option>${available.map(value => `<option value="${escape(value)}">${escape(effortLabels[value] || value)}</option>`).join('')}`;
    effort.value = available.includes(prior) ? prior : '';
    queueSave();
  });
  providerSelect?.addEventListener('change', () => {
    liveProviderSelection[providerKey] = providerSelect.value;
    const next = modelProviders(catalog).find(provider => provider.id === providerSelect.value)?.models[0];
    model.innerHTML = modelOptionsHtml(catalog, providerSelect.value, next?.id || null, escape, autoProjectModel ? '项目自动选型 · 聊天默认' : `默认${snapshot?.default_model ? ` · ${catalog.find(item => item.id === snapshot.default_model)?.name || snapshot.default_model}` : ''}`);
    const available = catalog.find(item => item.id === model.value)?.efforts || Object.keys(effortLabels);
    effort.innerHTML = `<option value="">默认</option>${available.map(value => `<option value="${escape(value)}">${escape(effortLabels[value] || value)}</option>`).join('')}`;
    effort.value = '';
    queueSave();
  });
  effort.addEventListener('change', queueSave);
  host.querySelector<HTMLSelectElement>('#live-profile')?.addEventListener('change', event => {
    const id = conversation.id, profile = (event.target as HTMLSelectElement).value || null;
    settingsPending++;
    settingsQueue = settingsQueue.then(async () => {
      let failed = false;
      try {
        const saved = await invoke<ConversationDetail>('set_session_profile', { id, agentId: 'hermes-win', profile });
        if (detail?.conversation.id === id) detail.sessions = saved.sessions;
        toast(`这个会话的 Hermes 改用${profile ? ` profile「${profile}」` : '默认 profile'}，下一条消息起生效`);
      } catch (error) { failed = true; toast(errorText(error), true); }
      finally {
        settingsPending--;
        if (!settingsPending && selectedId === id && screen === 'chat') renderLiveSettings(failed);
      }
    });
  });
  host.querySelector('#live-reset')!.addEventListener('click', () => { delete liveProviderSelection[providerKey]; model.value = ''; effort.value = ''; queueSave(); });
  const nextStatus = host.querySelector('#live-setting-status')!;
  nextStatus.textContent = busyIn(snapshot, conversation.id) ? '下一条生效 · 当前回复保留原参数' : snapshot?.connection === 'connected' ? '切换即保存 · 下一条消息生效' : '切换即保存 · 连接后应用';
}

function showModelSettings(initialAgent?: string) {
  if (!detail) return;
  if (detail.project) { setMembersOpen(true); return; }
  const conversation = detail.conversation;
  const agentId = initialAgent && conversation.members.includes(initialAgent) ? initialAgent : conversation.members[0];
  const settings = detail.sessions.find(session => session.agent_id === agentId)!;
  const snapshot = runtimes[agentId];
  const connected = snapshot?.connection === 'connected';
  const catalog = connected ? snapshot.models : [];
  const labels: Record<string, string> = { none: '关闭思考', off: '关闭思考', minimal: '最少', low: '低', medium: '中', high: '高', xhigh: '很高', max: '最大', ultra: 'Ultra' };
  const inherited = snapshot?.default_model;
  const providers = modelProviders(catalog);
  const provider = selectedProvider(catalog, settings.model || inherited);
  const providerControl = providers.length > 1 ? `<label class="field">提供商<select id="session-provider">${providerOptionsHtml(catalog, provider, escape)}</select></label>` : '';
  const modelControl = `<select id="session-model" name="model">${modelOptionsHtml(catalog, provider, settings.model, escape, `沿用本机默认${inherited ? ` · ${catalog.find(item => item.id === inherited)?.name || inherited}` : ''}`)}${settings.model && !catalog.some(model => model.id === settings.model) ? `<option value="${escape(settings.model)}" selected>${escape(settings.model)} · 当前目录不可用</option>` : ''}</select>`;
  // 模型目录来自该成员的原生进程，只有连接时读得到。没连接就给一个一键入口，别让人对着空下拉没法下手。
  const note = connected
    ? (agentId === 'codex-win' ? '选项来自本机 Codex 模型目录；实际调用成功才表示模型可用。' : agentId === 'claude-win' ? '模型与强度等级来自本机 Claude Code 账户的模型目录；强度以 --effort 传给 Claude Code。' : '模型来自 Hermes 原生目录；思考强度传给当前 agent，由 Hermes 根据模型与提供商映射。')
    : `${snapshot ? '连接成员后可读取模型目录。当前设置只保存到本机会话，发送时再校验。' : '该成员尚未接入。设置仅保存在本机，接入后才能应用到真实会话。'} <button type="button" class="text-button" id="model-connect">连接并读取模型</button>`;
  openModal('会话模型设置', '每位成员分别保存，从下一条消息开始使用。', `<form id="model-form"><label class="field">会话成员<select id="settings-agent">${conversation.members.map(id => `<option value="${escape(id)}" ${id === agentId ? 'selected' : ''}>${escape(member(id).name)}</option>`).join('')}</select></label>${providerControl}<label class="field">模型${modelControl}</label><label class="field">思考强度<select id="session-effort" name="effort"></select></label><p class="model-setting-note">${note}</p><p class="form-error" role="alert"></p><div class="modal-footer"><button type="button" class="secondary" id="reset-model">恢复默认</button><button class="primary" ${conversation.archived ? 'disabled' : ''}>保存设置${icon('check')}</button></div></form>`);
  const form = modal.querySelector<HTMLFormElement>('#model-form')!;
  const modelInput = form.querySelector<HTMLInputElement | HTMLSelectElement>('#session-model')!;
  const effortInput = form.querySelector<HTMLSelectElement>('#session-effort')!;
  const updateEfforts = (desired = effortInput.value) => {
    const selected = catalog.find(model => model.id === (modelInput.value || inherited));
    const efforts = selected ? selected.efforts : Object.keys(labels);
    effortInput.innerHTML = `<option value="">沿用默认强度</option>${efforts.map(effort => `<option value="${escape(effort)}">${escape(labels[effort] || effort)}</option>`).join('')}`;
    effortInput.value = efforts.includes(desired) ? desired : '';
  };
  updateEfforts(settings.reasoning_effort || '');
  modelInput.addEventListener('change', () => updateEfforts());
  form.querySelector<HTMLSelectElement>('#session-provider')?.addEventListener('change', event => {
    const selectedProviderId = (event.target as HTMLSelectElement).value;
    modelInput.innerHTML = modelOptionsHtml(catalog, selectedProviderId, null, escape, `沿用本机默认${inherited ? ` · ${catalog.find(item => item.id === inherited)?.name || inherited}` : ''}`);
    updateEfforts('');
  });
  form.querySelector('#settings-agent')!.addEventListener('change', event => { showModelSettings((event.target as HTMLSelectElement).value); });
  form.querySelector('#reset-model')!.addEventListener('click', () => { modelInput.value = ''; updateEfforts(''); });
  form.querySelector('#model-connect')?.addEventListener('click', async () => {
    // 连接会返回快照（含模型目录），回来重开这个弹窗，模型下拉就有选项了。
    modal.close();
    await connectAgent(agentId);
    showModelSettings(agentId);
  });
  form.addEventListener('submit', async event => {
    event.preventDefault();
    const button = form.querySelector<HTMLButtonElement>('[type=submit], .primary')!;
    button.disabled = true;
    try {
      await invoke<ConversationDetail>('set_session_settings', { id: conversation.id, agentId, model: modelInput.value || null, reasoningEffort: effortInput.value || null });
      modal.close();
      if (selectedId === conversation.id && screen === 'chat') await selectConversation(conversation.id);
      toast(`${member(agentId).name} 的会话设置已保存${snapshot?.connection === 'connected' ? '，下一条消息生效' : '，连接后应用'}`);
    } catch (error) { form.querySelector('.form-error')!.textContent = errorText(error); }
    finally { button.disabled = false; }
  });
}

function showCreate(initialKind: 'direct' | 'group' = 'group') {
  openModal('新建会话', '选择对话成员，为这个话题留一个独立空间。', `<form id="create-form"><div class="kind-switch"><button type="button" data-kind="direct" class="${initialKind === 'direct' ? 'selected' : ''}">${icon('chat')}私聊</button><button type="button" data-kind="group" class="${initialKind === 'group' ? 'selected' : ''}">${icon('group')}群聊</button></div><label class="field">会话名称<input name="title" required maxlength="80" placeholder="例如：框架开发 / 今天的想法" autocomplete="off"></label><span class="field-label">${initialKind === 'group' ? '选择一至五位成员（同一成员在项目里多开的会话也算成员）' : '选择一位成员'}</span><div class="member-options">${memberOptions(initialKind === 'group' ? ['hermes-win', 'codex-win', 'dsh-win'] : ['codex-win'], initialKind === 'group' ? 'checkbox' : 'radio')}</div><p class="form-error" role="alert"></p><div class="modal-footer"><span>现有会话与私人记忆保持独立</span><button class="primary" type="submit">创建会话${icon('arrow')}</button></div></form>`);
  const form = modal.querySelector<HTMLFormElement>('#create-form')!;
  let kind = initialKind;
  // 原地切换私聊/群聊：不关弹窗重开，标题输入框保留、切换按钮的底色能过渡。
  form.querySelectorAll<HTMLButtonElement>('[data-kind]').forEach(button => button.addEventListener('click', () => {
    if (button.dataset.kind === kind) return;
    kind = button.dataset.kind as 'direct' | 'group';
    form.querySelectorAll('[data-kind]').forEach(other => other.classList.toggle('selected', other === button));
    form.querySelector('.field-label')!.textContent = kind === 'group' ? '选择一至五位成员（同一成员在项目里多开的会话也算成员）' : '选择一位成员';
    form.querySelector('.member-options')!.innerHTML = memberOptions(kind === 'group' ? ['hermes-win', 'codex-win', 'dsh-win'] : ['codex-win'], kind === 'group' ? 'checkbox' : 'radio');
  }));
  form.addEventListener('submit', async event => {
    event.preventDefault();
    const data = new FormData(form);
    const button = form.querySelector<HTMLButtonElement>('[type=submit]')!; button.disabled = true;
    try {
      const conversation = await invoke<Conversation>('create_conversation', { title: String(data.get('title') || ''), kind, members: data.getAll('member').map(String) });
      modal.close(); setMobileView('chat'); archived = false; search = ''; filter = 'all'; document.querySelector<HTMLInputElement>('#search')!.value = '';
      await refreshList(); await selectConversation(conversation.id); toast('新的会话已创建');
    } catch (error) { form.querySelector('.form-error')!.textContent = errorText(error); }
    finally { button.disabled = false; }
  });
  form.querySelector<HTMLInputElement>('[name=title]')!.focus();
}


function showConversationActions() {
  if (!detail) return;
  const conversation = detail.conversation;
  openModal('会话设置', '改名与归档会保留历史和会话映射。', `<form id="rename-form"><label class="field">会话名称<input name="title" required maxlength="80" value="${escape(conversation.title)}"></label><p class="form-error" role="alert"></p><button class="primary full-width">${icon('edit')}保存名称</button></form><div class="action-divider"></div><button id="archive-action" class="settings-action">${icon('archive')}<span>${conversation.archived ? '恢复会话' : '归档会话'}</span><small>${conversation.archived ? '回到最近会话' : '保留全部历史'}</small></button><button id="delete-action" class="settings-action danger">${icon('close')}<span>删除会话</span><small>删除前会再次确认</small></button>`);
  const form = modal.querySelector<HTMLFormElement>('#rename-form')!;
  if (conversation.kind === 'group') {
    const button = document.createElement('button');
    button.className = 'settings-action';
    button.id = 'members-action';
    button.innerHTML = `${icon('group')}<span>管理群聊成员</span><small>${conversation.members.length} 位成员</small>`;
    button.addEventListener('click', () => { modal.close(); setMembersOpen(true); });
    modal.querySelector('#archive-action')!.before(button);
    const bind = main.querySelector<HTMLButtonElement>('#bind-project');
    if (bind) {
      const project = detail.project;
      const item = document.createElement('button');
      item.className = 'settings-action';
      item.disabled = bind.disabled;
      item.innerHTML = `${icon('folder')}<span>${project ? '项目目录与开发摘要' : '选择项目目录'}</span><small>${project ? `${escape(project.name)} · 摘要${project.summary_enabled ? '已共享' : '未共享'}` : '还没绑定'}</small>`;
      item.addEventListener('click', () => { modal.close(); void showProjectBinding(); });
      button.before(item);
    }
  }
  form.addEventListener('submit', async event => {
    event.preventDefault();
    try { await invoke('rename_conversation', { id: conversation.id, title: String(new FormData(form).get('title') || '') }); modal.close(); await refreshList(); await selectConversation(conversation.id); toast('会话名称已更新'); }
    catch (error) { form.querySelector('.form-error')!.textContent = errorText(error); }
  });
  modal.querySelector('#archive-action')!.addEventListener('click', () => { modal.close(); void toggleArchive(conversation); });
  modal.querySelector('#delete-action')!.addEventListener('click', () => { modal.close(); confirmDeleteConversation(conversation); });
}

/// 归档/恢复会话（设置弹窗与侧栏右键菜单共用）。
async function toggleArchive(conversation: Conversation) {
  try {
    await invoke('archive_conversation', { id: conversation.id, archived: !conversation.archived });
    toast(conversation.archived ? '会话已恢复' : '会话已归档');
    // 侧栏留在当前列表（不跳去归档/最近）：归档的会话从列表里消失，右边照样开着它。
    await refreshList();
    if (selectedId === conversation.id) await selectConversation(conversation.id);
  } catch (error) { toast(errorText(error), true); }
}

/// 删除会话前二次确认（设置弹窗与侧栏右键菜单共用）。
function confirmDeleteConversation(conversation: Conversation) {
  openModal('删除这个会话？', `“${conversation.title}”中的 ${conversation.message_count} 条本地消息和会话映射将被删除。`, `<p class="delete-notice">此操作不可撤销。其他会话保持独立。</p><div class="modal-footer"><button class="secondary" id="cancel-delete">保留会话</button><button class="danger-button" id="confirm-delete">确认删除</button></div>`);
  modal.querySelector('#cancel-delete')!.addEventListener('click', () => modal.close());
  modal.querySelector('#confirm-delete')!.addEventListener('click', async () => {
    const button = modal.querySelector<HTMLButtonElement>('#confirm-delete')!; button.disabled = true;
    try {
      await invoke('delete_conversation', { id: conversation.id }); localStorage.removeItem(draftKey(conversation.id)); modal.close();
      if (selectedId === conversation.id) {
        detail = null; selectedId = ''; localStorage.removeItem('hub.selected'); setMobileView('list'); await refreshList();
        if (conversations[0]) await selectConversation(conversations[0].id); else renderChat();
      } else await refreshList();
      toast('会话已删除');
    } catch (error) {
      if (errorText(error).includes('会话不存在')) { modal.close(); await refreshList(); toast('会话已不存在，已从列表移除'); return; }
      toast(errorText(error), true); button.disabled = false;
    }
  });
}

// `ServiceInfo` and the update-check result shapes live in `./types`.

// Card order matches the four managed members rendered by `renderServices`.
const serviceCardOrder = ['hermes-win', 'codex-win', 'dsh-win', 'claude-win', 'opencode-win', 'antigravity-win', 'albion-wsl'] as const;

// Passes through only the backend's real data: a version comes from the runtime handshake
// (or a later install manifest), otherwise "unknown" is shown. No update claim is made here.
function serviceVersionText(info: ServiceInfo | undefined, snapshot: RuntimeSnapshot) {
  const version = info ? info.runtime_version : snapshot.version;
  if (!version) return '版本未检测';
  const source = info ? info.version_source : 'handshake';
  return `运行 v${escape(version.replace(/^v/i, ''))} · 来源 ${escape(source)}`;
}

function serviceStatusHtml(info: ServiceInfo | undefined, snapshot: RuntimeSnapshot) {
  const connection = info?.connection ?? snapshot.connection;
  const busy = info ? info.busy : snapshot.connection === 'connecting' || busySnapshot(snapshot);
  const label = connection === 'connected' ? '接口已连接' : connection === 'connecting' ? '正在连接' : '未连接';
  // 后端给的是状态码，界面上说人话；没见过的状态码照原样显示，不吞掉。
  const updateLabels: Record<string, string> = { unchecked: '未检测', managed: '同席管理的版本', external: '本机安装的版本', maintenance: '维护中' };
  const update = info ? (updateLabels[info.update_state] ?? escape(info.update_state)) : '未检测';
  // 状态块两行对齐：连接（含运行版本）/ 更新；安装那一行由接入扫描画在上面。
  return `<div class="fact-row"><span class="fact-label">连接</span><span class="status-dot ${connection === 'connected' ? '' : 'muted'}"></span><span>${label}${busy ? ' · 运行中' : ''}</span><span class="fact-sub" title="${serviceVersionText(info, snapshot)}">${serviceVersionText(info, snapshot)}</span>${info?.verified === false ? '<span class="unverified-version" title="同席没在这个版本上测过，遇到问题先导出诊断">未验证版本</span>' : ''}</div><div class="fact-row"><span class="fact-label">更新</span><span data-service-update>${update}</span></div>`;
}

// The backend re-detects the service under its maintenance lock and reports the
// latest published release. This flow is check-only: nothing is downloaded and the
// installation is never changed, so no prepare or apply call belongs here.
/// 「检查更新」的结果按成员存下来（徽标文字 + 详情），每次重绘后重新贴上。
const serviceChecks: Record<string, { badge: string; detail: string; tip: string }> = {};

/// 把上次的检查结论贴回卡片（重绘后也要贴，否则结论会被冲掉）。
function applyCheckResult(card: HTMLElement, agentId: string) {
  const saved = serviceChecks[agentId];
  if (!saved) return;
  const badge = card.querySelector<HTMLElement>('[data-service-update]');
  if (badge) badge.textContent = saved.badge.replace(/^更新：/, '');
  const host = card.querySelector<HTMLElement>('.service-check-result');
  // 结论行不显示（保留在 DOM 里给验收读），细节挂卡片悬停。
  if (host) { host.innerHTML = saved.detail; host.title = saved.tip; }
  card.title = saved.tip;
}

async function checkServiceUpdate(agentId: string, card: HTMLElement) {
  const button = card.querySelector<HTMLButtonElement>('[data-service-check]');
  const host = card.querySelector<HTMLElement>('.service-check-result');
  if (!button || !host) return;
  button.disabled = true;
  button.textContent = '检查中…';
  try {
    const result = await invoke<ServiceCheckResult>('check_service_update', { serviceId: agentId });
    const stamp = Number(result.checked_at);
    const checkedAt = Number.isFinite(stamp) ? `${date(stamp)} ${time(stamp)}` : result.checked_at;
    const runtime = result.runtime_version ? `运行 v${escape(result.runtime_version)}` : '运行版本未检测';
    const installed = result.installed_version ? `安装 v${escape(result.installed_version)}` : '安装版本未检测';
    const latest = result.latest_version ? `发行 v${escape(result.latest_version)}` : '发行版本未知';
    // Only a real backend verdict is shown: null means the remote comparison did not
    // complete, so the local detection is never presented as "up to date".
    // Claude 不查发行版：true/false 是「磁盘上的版本和连接时不同 / 相同」。
    const claude = agentId === 'claude-win';
    const verdict = claude
      ? (result.update_available === true ? '已自动更新，重启会话以应用' : result.update_available === false ? '运行的就是已安装的版本' : '未连接，无法比较版本')
      : result.update_available === true ? '发现新版本' : result.update_available === false ? '已与发行版本核对，无更新' : '未完成远程版本比较';
    const planLine = agentId === 'dsh-win' || agentId === 'codex-win'
      ? '可准备隔离候选后再更新；当前检查没有更改安装'
      : agentId === 'hermes-win'
        ? '更新会交接给 Hermes 自己的更新通道：它会退出并重启'
        : agentId === 'claude-win'
          ? 'Claude Code 会自己自动更新；检测到已更新时点「重启」，重连后用上新版本和新的模型目录'
        : agentId === 'opencode-win'
          ? 'OpenCode 用它自己的 opencode upgrade 更新，更新后点「重启」'
        : agentId === 'antigravity-win'
          ? 'Antigravity 用它自己的 agy update 更新，更新后点「重启」'
        : result.update_available === null ? '仅本地版本检测，同席不代更新' : '由外部安装维护，同席不代你更新';
    // 这行字贴着按钮显示很格格不入：卡片上不再出现结论行，只留在 DOM 里供验收读取，
    // 细节挂到卡片悬停上，要看再hover。
    const detail = `<span>${escape(verdict)} · ${escape(checkedAt)}</span>`;
    const tip = `${result.note} · ${runtime} · ${installed} · ${latest} · 来源 ${result.version_source} · 检查来源 ${result.check_source} · ${verdict} · ${planLine}`;
    // 结论存成状态再渲染，别只写一次 DOM：服务页会因 inventory / 运行时变化整页重绘，
    // 一次性的写入会被那次重绘冲掉（徽标退回「未检测」，看着像检查没生效）。
    serviceChecks[agentId] = {
      badge: claude
        ? `更新：${result.update_available === true ? `已自动更新到 v${result.installed_version}，重启会话以应用` : result.update_available === false ? '无待应用的更新' : '未检测'}`
        : `更新：${result.update_available === true ? (result.latest_version ? `发现新版本 v${result.latest_version}` : '发现新版本') : result.update_available === false ? '已是最新' : '未检测'}`,
      detail,
      tip,
    };
    applyCheckResult(card, agentId);
  } catch (error) { toast(errorText(error), true); }
  finally { if (button.isConnected) { button.disabled = false; button.textContent = '检查更新'; } }
}

// 停掉本软件自己启动的原生子进程并重新连接：维护门禁在后端，期间拒绝新消息与任务。
// 成功后用返回的真实快照接管运行时；在服务页时整体重绘卡片。
async function restartService(agentId: string, card: HTMLElement) {
  const button = card.querySelector<HTMLButtonElement>('[data-service-restart]');
  if (!button) return;
  button.disabled = true;
  button.textContent = '重启中…';
  try {
    adoptRuntime(await invoke<RuntimeSnapshot>('restart_service', { serviceId: agentId }), agentId);
    toast(`${member(agentId).name} 已重启`);
    if (screen === 'services') renderServices();
  } catch (error) { toast(errorText(error), true); }
  finally { if (button.isConnected) { button.disabled = false; button.textContent = '重启'; } }
}

// 出了新模型时用：不重启、不打断正在跑的对话，只让后端把这位成员的模型目录重读一遍。
async function refreshModels(agentId: string, button: HTMLButtonElement) {
  button.disabled = true;
  button.textContent = '刷新中…';
  try {
    const before = new Set(runtimes[agentId].models.map(model => model.id));
    const snapshot = await invoke<RuntimeSnapshot>('refresh_models', { serviceId: agentId });
    adoptRuntime(snapshot, agentId);
    updateRuntimeControls();
    const added = snapshot.models.filter(model => !before.has(model.id)).map(model => model.name || model.id);
    toast(`${member(agentId).name} 的模型已刷新：共 ${snapshot.models.length} 个${added.length ? `，新增 ${added.join('、')}` : '，没有新增'}`);
  } catch (error) { toast(errorText(error), true); }
  finally { if (button.isConnected) { button.disabled = false; button.textContent = '刷新模型'; } }
}

// DSH 的隔离更新状态只来自后端：卡片只显示真实版本，不渲染计划标识、磁盘槽路径或原始记录。
const serviceUpdates: Record<string, ServiceUpdateStatus> = {};
const servicePending: Record<string, 'update' | 'rollback' | null> = {};
const serviceVersion = (value: string) => escape(value.replace(/^v/i, ''));

// 只反映后端状态：没有已验证候选就不能启用，没有可回退版本就不能回退。
function paintServiceUpdate(card: HTMLElement, agentId: string) {
  const host = card.querySelector<HTMLElement>('.service-update');
  if (!host) return;
  const status = serviceUpdates[agentId];
  const pending = servicePending[agentId] || null;
  const revertible = !!status?.rollback_available;
  const upgrade = card.querySelector<HTMLButtonElement>('[data-service-upgrade]');
  if (upgrade) { upgrade.disabled = pending !== null; upgrade.textContent = pending === 'update' ? '更新中…' : '更新'; }
  const revert = card.querySelector<HTMLButtonElement>('[data-service-rollback]');
  if (revert) { revert.disabled = pending !== null || !revertible; revert.textContent = pending === 'rollback' ? '回退中…' : '回退上一版'; }
  const lines: string[] = [];
  if (status?.active_version) lines.push(`当前 v${serviceVersion(status.active_version)}`);
  if (status?.candidate_version) lines.push(`候选 v${serviceVersion(status.candidate_version)} · 已验证接口待启用`);
  if (revertible && status?.previous_version) lines.push(`可回退到 v${serviceVersion(status.previous_version)}`);
  host.hidden = lines.length === 0;
  host.innerHTML = lines.map(line => `<span>${line}</span>`).join('');
}

/// 最近一次 `service_inventory` 的结果：卡片重画（例如更新状态回填）时不该把版本与徽标弄丢。
const serviceInventory = new Map<string, ServiceInfo>();

function paintServiceCard(card: HTMLElement, agentId: string, info?: ServiceInfo) {
  // 没显式给 inventory 就取最近一次的：否则一次不带 info 的重画会把状态行退回占位符。
  const resolved = info ?? serviceInventory.get(agentId);
  const snapshot = runtimes[agentId];
  const connection = resolved?.connection ?? snapshot.connection;
  // 先放开上次因维护动作锁住的按钮（「更多」、菜单项等下面不单独管的也在内），再按当前状态重新判断。
  card.querySelectorAll<HTMLButtonElement>('button[data-pending-lock]').forEach(item => { item.disabled = false; delete item.dataset.pendingLock; });
  card.querySelector('.service-status')!.innerHTML = serviceStatusHtml(resolved, snapshot);
  const control = card.querySelector<HTMLButtonElement>('[data-service-connect]')!;
  control.disabled = connection === 'connecting';
  control.id = `service-${harnessKey(agentId)}-control`;
  control.textContent = connection === 'connected' ? `断开 ${globalMember(baseAgent(agentId)).name}` : connection === 'connecting' ? '正在连接…' : `连接 ${globalMember(baseAgent(agentId)).name}`;
  control.title = '连接本机原生接口，当前仅支持独立私聊';
  control.onclick = () => void (connection === 'connected' ? disconnectAgent(agentId) : connectAgent(agentId));
  const check = card.querySelector<HTMLButtonElement>('[data-service-check]')!;
  check.disabled = connection === 'connecting';
  check.onclick = () => void checkServiceUpdate(agentId, card);
  const restart = card.querySelector<HTMLButtonElement>('[data-service-restart]')!;
  restart.hidden = connection !== 'connected';
  restart.disabled = connection !== 'connected';
  restart.textContent = '重启';
  restart.onclick = () => void restartService(agentId, card);
  const models = card.querySelector<HTMLButtonElement>('[data-service-models]')!;
  models.hidden = connection !== 'connected';
  models.onclick = () => void refreshModels(agentId, models);
  const upgrade = card.querySelector<HTMLButtonElement>('[data-service-upgrade]');
  if (upgrade) upgrade.onclick = () => void updateService(agentId);
  const revert = card.querySelector<HTMLButtonElement>('[data-service-rollback]');
  if (revert) revert.onclick = () => void rollbackServiceUpdate(agentId, card);
  paintServiceUpdate(card, agentId);
  // 维护动作在途时整张卡的操作都禁用：进度由后端维护，界面不自行推断完成。
  if (servicePending[agentId]) card.querySelectorAll<HTMLButtonElement>('.service-actions button:not(:disabled)').forEach(item => { item.disabled = true; item.dataset.pendingLock = ''; });
  applyCheckResult(card, agentId);
}

/// 维护动作结束后重画这张卡。
///
/// **不看调用方传进来的 card**：动作期间可能整页重绘（`adoptRuntime` 在服务页会重画），
/// 旧引用已经脱离文档；此时那句「card.isConnected 才重画」会被跳过，而重绘时
/// `servicePending` 还在，按钮被整体禁掉——再没人放开，于是卡片看起来卡死。
function repaintServiceCard(agentId: string) {
  if (screen !== 'services') return;
  const card = main.querySelector<HTMLElement>(`.service-card[data-service-id="${agentId}"]`);
  if (card) paintServiceCard(card, agentId);
}

// 一键更新：后端把成员更新到最新版（DSH / Codex 走可回退的隔离安装）并重新接入同席。
async function updateService(agentId: string) {
  if (servicePending[agentId]) return;
  servicePending[agentId] = 'update';
  repaintServiceCard(agentId);
  let applied = false;
  try {
    adoptRuntime(await invoke<RuntimeSnapshot>('update_service', { serviceId: agentId }), agentId);
    if (['dsh-win', 'codex-win'].includes(agentId)) serviceUpdates[agentId] = await invoke<ServiceUpdateStatus>('service_update_status', { serviceId: agentId });
    applied = true;
    const version = runtimes[agentId]?.version;
    toast(`${member(agentId).name} 已更新${version ? `到 v${String(version).replace(/^v/i, '')}` : ''}并接入`);
  } catch (error) { toast(`${member(agentId).name}：${errorText(error)}`, true); }
  finally { servicePending[agentId] = null; }
  await refreshAfterSwitch(applied, agentId);
}

/// 启用 / 回退换了正在用的那份安装：重新扫描本机（「安装」一栏的版本来自扫描）再整页重画；
/// 失败时只重画这张卡把按钮放开。
async function refreshAfterSwitch(applied: boolean, agentId: string) {
  if (applied) {
    // 上次「检查更新」比的是换之前的版本，结论已经过时，要重新检查。
    delete serviceChecks[agentId];
    await scanAgents().catch(() => {});
  }
  if (screen !== 'services') return;
  if (applied) renderServices();
  else repaintServiceCard(agentId);
}

// 回退只在后端报告可回退时可用；成功后接管真实快照并整体重绘服务页。
async function rollbackServiceUpdate(agentId: string, card: HTMLElement) {
  if (!serviceUpdates[agentId]?.rollback_available) { toast('当前没有可回退的版本', true); return; }
  if (servicePending[agentId]) return;
  servicePending[agentId] = 'rollback';
  paintServiceCard(card, agentId);
  let applied = false;
  try {
    adoptRuntime(await invoke<RuntimeSnapshot>('rollback_service_update', { serviceId: agentId }), agentId);
    serviceUpdates[agentId] = await invoke<ServiceUpdateStatus>('service_update_status', { serviceId: agentId });
    applied = true;
    toast(`${member(agentId).name} 已回退到上一版本`);
  } catch (error) { toast(errorText(error), true); }
  finally { servicePending[agentId] = null; }
  await refreshAfterSwitch(applied, agentId);
}

function renderServices() {
  disposeProjectTranscript();
  // 已在服务页里重画（连接、断开、安装后）保住滚动位置，别弹回顶部。
  const keepTop = main.dataset.view === 'services' ? main.querySelector('.services-content')?.scrollTop ?? 0 : 0;
  ++detailGeneration; screen = 'services'; setMobileView('chat'); renderList(); enterView('services');
  // 「导出诊断」写到电脑的「下载」文件夹并在资源管理器里选中它：手机上没意义，入口只给桌面窗口。
  main.innerHTML =`<header class="chat-header"><div><h1>成员与服务</h1></div><div class="header-actions"><button id="update-all" class="secondary" title="把已安装的成员依次更新到最新版并重新接入（阿尔比恩除外）">全部更新</button>${isRemote ? '' : '<button id="export-diagnostics" class="secondary" title="把成员连接与版本、最近 7 天的失败原因脱敏后存到「下载」文件夹，不含会话内容">导出诊断</button>'}<button id="back-to-chat" class="secondary">${icon('chat')}返回会话</button></div></header><div class="services-content">${setupBanner(escape)}<div class="self-avatar-row">${avatarPicker('user', ownFace('large'), '换你的头像')}<div><strong>你的头像</strong><span>在私聊、群聊和项目里代表你</span></div></div><form id="workspace-form" class="self-avatar-row workspace-row"><div><strong>默认工作文件夹</strong><span>私聊没单独指定文件夹时，各成员各会话在这里分开建子文件夹；留空用同席数据目录</span></div><input name="root" placeholder="例如 D:\\Work" spellcheck="false" aria-label="默认工作文件夹">${folderButton('选择默认工作文件夹')}<button class="secondary">保存</button></form><div class="service-grid">${agents.map(agent => {
    const companion = agent.id === 'albion-wsl';
    const managed = ['dsh-win', 'codex-win'].includes(agent.id);
    // 每张卡同样的结构：标题（可改名）· 说明 · 状态块 · 三个主按钮（连接/安装、检查更新或配置陪伴、更多）。
    return `<article class="service-card" data-service-id="${escape(agent.id)}"><header class="service-card-head">${avatarPicker(`agent:${agent.id}`, avatar(agent, 'large', false))}<div class="service-card-title"><div class="service-name"><h3 data-agent-name>${escape(agent.name)}</h3><button type="button" class="rename-agent" data-rename-agent="${escape(agent.id)}" title="给这位成员改名（清空恢复默认）" aria-label="改名">✎</button></div><strong>${escape(agent.subtitle)}</strong></div><span class="service-location">${escape(agent.location)}</span></header><p class="service-role">${escape(agent.role)}</p><div class="service-facts">${setupLine(agent.id, escape)}<div class="service-status"><span class="status-dot muted"></span>待接入<span>版本未检测</span></div></div>${agent.id === 'hermes-win' && isTauri() ? '<form id="hermes-profile-form" class="hermes-profile"><label><span>默认 profile</span><select name="profile" aria-label="Hermes 默认 profile" title="没单独选 profile 的会话用这个；每个会话可以在会话设置栏里另选。换了会断开 Hermes，下次连接生效"><option value="">Hermes 默认</option></select></label><button class="secondary">切换</button></form>' : ''}<div class="service-actions"><button data-service-connect class="secondary" disabled>连接</button>${companion ? '' : `<button type="button" class="primary" data-agent-install="${escape(agent.id)}" hidden>下载安装</button>`}${companion ? '<button type="button" class="secondary" data-companion-config>配置陪伴</button>' : '<button data-service-upgrade class="secondary" title="更新到最新版本并重新接入同席">更新</button>'}<div class="service-more"><button type="button" class="secondary" data-service-more aria-expanded="false" aria-haspopup="menu">更多<span aria-hidden="true">⌄</span></button><div class="service-menu" role="menu"><button data-service-check role="menuitem" title="只读核对安装、运行与发行版本，不改动安装">检查更新</button><button data-service-models role="menuitem" hidden title="重新读取这位成员能用的模型，不打断正在进行的对话">刷新模型</button><button data-service-restart role="menuitem" hidden title="停掉本软件自己启动的原生子进程并重新连接，期间拒绝新消息与任务">重启</button>${companion ? '' : `<button type="button" role="menuitem" data-agent-setup="${escape(agent.id)}">登录 / 初次配置</button><a role="menuitem" data-agent-docs target="_blank" rel="noreferrer">官方说明</a>`}${managed ? `<button data-service-rollback role="menuitem" disabled title="只在存在可回退的上一版本时可用">回退上一版</button>` : ''}</div></div></div><div class="service-check-result" hidden></div>${managed ? '<div class="service-update" hidden></div>' : ''}</article>`;
  }).join('')}</div>${isTauri() ? remoteGatewayCard() : ''}<div class="storage-card"><div>${icon('settings')}<strong>独立的本地数据</strong><span>v${escape(info?.version || '0.1.0')}</span></div><p>会话与消息草稿保存到本机，现有 agent 的配置与服务不受影响。</p><code>${escape(info?.database_path || '')}</code></div></div>`;
  main.querySelector('#back-to-chat')!.addEventListener('click', () => { screen = 'chat'; if (selectedId) void selectConversation(selectedId); else renderChat(); });
  main.querySelector<HTMLButtonElement>('#update-all')!.addEventListener('click', async event => {
    const button = event.currentTarget as HTMLButtonElement;
    button.disabled = true;
    // 一个一个来：npm / 自更新器并发跑会互相抢锁。
    for (const agent of agents) if (agent.id !== 'albion-wsl' && scanned().find(item => item.id === agent.id)?.installed) await updateService(agent.id);
    if (button.isConnected) button.disabled = false;
  });
  main.querySelector<HTMLButtonElement>('#export-diagnostics')?.addEventListener('click', async event => {
    const button = event.currentTarget as HTMLButtonElement;
    button.disabled = true;
    try { toast(`诊断已存到 ${await invoke<string>('export_diagnostics')}`); } catch (error) { toast(errorText(error), true); } finally { button.disabled = false; }
  });
  main.querySelector('.services-content')?.scrollTo(0, keepTop);
  const cards = [...main.querySelectorAll<HTMLElement>('.service-card')];
  const paint = (inventory?: Map<string, ServiceInfo>) => {
    if (screen !== 'services') return;
    cards.forEach((card, index) => {
      const agentId = card.dataset.serviceId || serviceCardOrder[index];
      paintServiceCard(card, agentId, inventory?.get(agentId));
    });
  };
  paint();
  wireSetup();
  wireServiceMenus();
  if (isTauri()) wireRemoteGateway();
  wireAgentRename();
  const workspace = main.querySelector<HTMLFormElement>('#workspace-form')!;
  void invoke<string | null>('default_workspace').then(root => { workspace.querySelector('input')!.value = root || ''; });
  workspace.addEventListener('submit', async event => {
    event.preventDefault();
    const root = workspace.querySelector('input')!.value.trim() || null;
    try { await invoke('set_default_workspace', { path: root }); toast(root ? '默认工作文件夹已保存，之后新开的私聊会话生效' : '已改回同席数据目录'); }
    catch (error) { toast(errorText(error), true); }
  });
  const hermesProfile = main.querySelector<HTMLFormElement>('#hermes-profile-form');
  if (hermesProfile) {
    const select = hermesProfile.querySelector('select')!;
    void invoke<{ current: string | null; options: string[] }>('hermes_profiles').then(({ current, options }) => {
      for (const name of new Set([...options, ...(current ? [current] : [])])) select.add(new Option(name, name));
      select.value = current || '';
    });
    hermesProfile.addEventListener('submit', async event => {
      event.preventDefault();
      const profile = select.value || null;
      try { await invoke('set_hermes_profile', { profile }); hermesProfileInfo = null; toast(`Hermes 默认改用${profile ? ` profile「${profile}」` : ' Hermes 自带的默认 profile'}，重新连接后生效`); renderServices(); }
      catch (error) { toast(errorText(error), true); }
    });
  }
  wireAvatarEdit();
  main.querySelectorAll<HTMLElement>('.service-card').forEach(paintInstall);
  if (!scanned().length) void scanAgents().then(paintSetup).catch(error => toast(errorText(error), true));
  // Read-only inventory merge; on failure keep the runtime-based cards instead of blanking the screen.
  // 失败要说出来：静默 catch 只会让「卡片停在占位符」变成一个查不出的幽灵。
  void invoke<ServiceInfo[]>('service_inventory')
    .then(items => {
      serviceInventory.clear();
      items.forEach(item => serviceInventory.set(item.id, item));
      paint(serviceInventory);
    })
    .catch(error => console.error('service_inventory 合并失败', error));
  // 更新状态以后端为准：只有页面仍在服务页且卡片仍然存在时才回填，离开后不写入。
  // 有受管安装槽的成员都要问一遍（现在 DSH 与 Codex 各一套自己的槽）。
  for (const id of ['dsh-win', 'codex-win']) {
    const card = cards.find(item => item.dataset.serviceId === id);
    if (!card) continue;
    void invoke<ServiceUpdateStatus>('service_update_status', { serviceId: id })
      .then(status => {
        if (screen !== 'services' || !card.isConnected) return;
        serviceUpdates[id] = status;
        paintServiceCard(card, id);
      })
      .catch(() => {});
  }
}

document.querySelector('#new-conversation')!.addEventListener('click', () => showCreate());
document.querySelectorAll<HTMLButtonElement>('[data-filter]').forEach(button => button.addEventListener('click', () => { filter = button.dataset.filter as typeof filter; renderList(); }));
installConversationMenu(document.querySelector<HTMLDivElement>('#conversation-list')!);
document.querySelector<HTMLInputElement>('#search')!.addEventListener('input', event => {
  search = (event.target as HTMLInputElement).value;
  // Invalidate an older request immediately, including the debounce interval.
  ++listGeneration; clearTimeout(searchTimer);
  searchTimer = setTimeout(() => void refreshList().catch(error => toast(errorText(error), true)), 180);
});
document.querySelector('#archive-filter')!.addEventListener('click', async () => {
  archived = !archived;
  try { await refreshList(); } catch (error) { toast(errorText(error), true); }
});
document.querySelector('#service-link')!.addEventListener('click', () => renderServices());
document.querySelector('#mobile-back')!.addEventListener('click', () => { setMembersOpen(false); setMobileView('list'); });
document.addEventListener('keydown', event => { if (event.ctrlKey && event.key.toLowerCase() === 'k') { event.preventDefault(); document.querySelector<HTMLInputElement>('#search')!.focus(); } });

/// 扫描结果回来后只重画接入横条和每张卡的安装行，不重画整页（卡上的更新状态保留）。
function paintSetup() {
  if (screen !== 'services') return;
  main.querySelector('#setup-center')?.replaceWith(Object.assign(document.createElement('div'), { innerHTML: setupBanner(escape) }).firstElementChild!);
  for (const card of main.querySelectorAll<HTMLElement>('.service-card')) { card.querySelector('.setup-line')?.replaceWith(Object.assign(document.createElement('div'), { innerHTML: setupLine(card.dataset.serviceId!, escape) }).firstElementChild!); paintInstall(card); }
  wireSetup();
}

function paintInstall(card: HTMLElement) {
  const env = scanned().find(item => item.id === card.dataset.serviceId);
  const install = card.querySelector<HTMLButtonElement>('[data-agent-install]');
  const connect = card.querySelector<HTMLButtonElement>('[data-service-connect]');
  if (install && connect) { install.hidden = !env || env.installed; connect.hidden = !!env && !env.installed; }
  const setup = card.querySelector<HTMLButtonElement>('[data-agent-setup]');
  if (setup && env) { setup.title = `在终端里运行：${env.setup_command}`; setup.disabled = !env.installed; }
  const docs = card.querySelector<HTMLAnchorElement>('[data-agent-docs]');
  if (docs && env) docs.href = env.docs;
}

/// 「更多」菜单：点开 / 点外面或 Esc 收起；同一时刻只开一个。
function wireServiceMenus() {
  const close = () => main.querySelectorAll<HTMLElement>('.service-more.open').forEach(menu => { menu.classList.remove('open'); menu.querySelector('[data-service-more]')?.setAttribute('aria-expanded', 'false'); });
  main.querySelectorAll<HTMLButtonElement>('[data-service-more]').forEach(button => button.onclick = event => {
    event.stopPropagation();
    const menu = button.closest<HTMLElement>('.service-more')!;
    const opening = !menu.classList.contains('open');
    close();
    if (opening) { menu.classList.add('open'); button.setAttribute('aria-expanded', 'true'); }
  });
  main.querySelectorAll<HTMLElement>('.service-menu').forEach(menu => menu.addEventListener('click', event => { if ((event.target as HTMLElement).closest('button:not(:disabled), a')) setTimeout(close, 0); }));
  const outside = (event: Event) => {
    if (screen !== 'services') { document.removeEventListener('pointerdown', outside, true); document.removeEventListener('keydown', key, true); return; }
    if (!(event.target as HTMLElement).closest?.('.service-more')) close();
  };
  const key = (event: KeyboardEvent) => { if (event.key === 'Escape') close(); };
  document.addEventListener('pointerdown', outside, true);
  document.addEventListener('keydown', key, true);
}

/// 「远程访问」：桌面起网关，把同一份前端开给装了 Tailscale 的手机。
/// 开关、状态都以后端为准；带令牌的 url 只在内存里给「复制」按钮用，不写进页面。
let remoteGateway: RemoteGatewayStatus | null = null;
/// 后端没有这几个命令（老版本）时，别让状态行永远停在「正在读取」。
let remoteGatewayMissing = false;

function remoteGatewayCard() {
  return `<section class="storage-card remote-card" id="remote-access"><div class="remote-head">${icon('panel')}<strong>远程访问</strong><label class="setup-auto"><input type="checkbox" data-remote-toggle>允许手机访问</label></div><p class="remote-line" data-remote-status>正在读取状态…</p><div class="remote-actions"><button type="button" class="secondary" data-remote-copy hidden>复制访问地址</button><button type="button" class="secondary" data-remote-reset hidden>重置令牌</button></div><p class="remote-tip">手机装 Tailscale 并登录同一账号，在同席 App 或手机浏览器里粘贴访问地址打开。</p></section>`;
}

function wireRemoteGateway() {
  const card = main.querySelector<HTMLElement>('#remote-access');
  if (!card) return;
  const toggle = card.querySelector<HTMLInputElement>('[data-remote-toggle]')!;
  const copy = card.querySelector<HTMLButtonElement>('[data-remote-copy]')!;
  const reset = card.querySelector<HTMLButtonElement>('[data-remote-reset]')!;
  toggle.onchange = async () => {
    toggle.disabled = true;
    try { remoteGateway = await invoke<RemoteGatewayStatus>('set_remote_gateway', { enabled: toggle.checked }); }
    catch (error) { toggle.checked = !toggle.checked; toast(errorText(error), true); }
    finally { toggle.disabled = false; paintRemoteGateway(); }
  };
  copy.onclick = async () => {
    const url = remoteGateway?.url;
    if (!url) { toast('还没有可复制的地址', true); return; }
    try { await navigator.clipboard.writeText(url); toast('访问地址已复制，发到手机浏览器打开'); }
    catch { toast('复制失败，请稍后再试', true); }
  };
  reset.onclick = async () => {
    if (!confirm('重置后，已经连上的手机要重新打开新地址。继续？')) return;
    reset.disabled = true;
    try { remoteGateway = await invoke<RemoteGatewayStatus>('reset_remote_gateway_token'); toast('令牌已重置，请把新地址发到手机'); }
    catch (error) { toast(errorText(error), true); }
    finally { reset.disabled = false; paintRemoteGateway(); }
  };
  paintRemoteGateway();
  // 进页面就问一次：网关可能在别的窗口或启动时就被打开过。
  void invoke<RemoteGatewayStatus>('remote_gateway_status')
    .then(status => { remoteGateway = status; paintRemoteGateway(); })
    .catch(error => { remoteGatewayMissing = true; console.error('remote_gateway_status 读取失败', error); paintRemoteGateway(); });
}

/// 只回填还活着的服务页：离开后到达的响应不该写进已经换掉的 DOM。
function paintRemoteGateway() {
  if (screen !== 'services') return;
  const card = main.querySelector<HTMLElement>('#remote-access');
  if (!card) return;
  const toggle = card.querySelector<HTMLInputElement>('[data-remote-toggle]')!;
  const line = card.querySelector<HTMLElement>('[data-remote-status]')!;
  const copy = card.querySelector<HTMLButtonElement>('[data-remote-copy]')!;
  const reset = card.querySelector<HTMLButtonElement>('[data-remote-reset]')!;
  const status = remoteGateway;
  if (!status) {
    line.textContent = remoteGatewayMissing ? '读不到远程访问状态，桌面可能需要更新' : '正在读取状态…';
    line.classList.toggle('error', remoteGatewayMissing);
    toggle.disabled = true;
    copy.hidden = reset.hidden = true;
    return;
  }
  toggle.disabled = false;
  toggle.checked = status.enabled;
  line.classList.toggle('error', !!status.error);
  // 状态行只放不带令牌的绑定地址；完整 url 从不出现在页面上。
  if (status.error) line.textContent = status.error;
  else if (status.running) line.innerHTML = status.address ? `运行中 · <code>${escape(status.address)}</code>` : '运行中';
  else line.textContent = status.enabled ? '正在启动…' : '未开启';
  copy.hidden = reset.hidden = !status.running;
}

/// 纯色头像可选的颜色（和界面配色协调，白字都看得清）。
const AVATAR_COLORS = ['#8b80c4', '#6f9fd8', '#4fa8b8', '#5fae86', '#d8a04f', '#e0806f', '#d47ba6', '#9a8478', '#5d6788', '#3a4157'];

/// 换头像：点头像弹出小面板——纯色、上传图片（裁成 256 的方形）、恢复默认。成员、你、群聊（含项目）共用。
function avatarPicker(target: string, face: string, title = '换头像') {
  return `<div class="avatar-edit" data-avatar-target="${escape(target)}"><button type="button" class="avatar-edit-button" data-avatar-menu title="${escape(title)}" aria-haspopup="dialog">${face}<span class="avatar-edit-hint" aria-hidden="true">${icon('camera')}</span></button><div class="avatar-picker" role="dialog" aria-label="${escape(title)}"><div class="avatar-swatches">${AVATAR_COLORS.map(color => `<button type="button" class="avatar-swatch" data-avatar-color="${color}" style="background:${color}" title="纯色头像" aria-label="纯色 ${color}"></button>`).join('')}</div><label class="avatar-picker-item">${icon('camera')}上传图片<input type="file" accept="image/*" hidden data-avatar-edit></label><button type="button" class="avatar-picker-item" data-avatar-reset>恢复默认头像</button></div></div>`;
}
async function saveAvatar(target: string, value: string | null) {
  if (target.startsWith('agent:')) { await invoke('set_agent_avatar', { agentId: target.slice('agent:'.length), avatar: value }); await reloadAgents(); return; }
  await invoke('set_own_avatar', { conversationId: target.startsWith('conversation:') ? target.slice('conversation:'.length) : null, avatar: value });
  await loadOwnAvatars();
  renderList();
  if (screen === 'services') renderServices(); else if (selectedId) await selectConversation(selectedId);
}
const closeAvatarPickers = () => document.querySelectorAll<HTMLElement>('.avatar-edit.open').forEach(item => item.classList.remove('open'));
document.addEventListener('pointerdown', event => { if (!(event.target as HTMLElement).closest?.('.avatar-edit')) closeAvatarPickers(); }, true);
document.addEventListener('keydown', event => { if (event.key === 'Escape') closeAvatarPickers(); }, true);
function wireAvatarEdit() {
  main.querySelectorAll<HTMLElement>('.avatar-edit[data-avatar-target]').forEach(box => {
    const target = box.dataset.avatarTarget!;
    const save = async (value: () => Promise<string | null> | string | null, done: string) => {
      try { const avatar = await value(); closeAvatarPickers(); await saveAvatar(target, avatar); toast(done); }
      catch (error) { toast(errorText(error), true); }
    };
    box.querySelector<HTMLButtonElement>('[data-avatar-menu]')!.onclick = event => {
      event.stopPropagation();
      const opening = !box.classList.contains('open');
      closeAvatarPickers();
      if (opening) box.classList.add('open');
    };
    box.querySelectorAll<HTMLButtonElement>('[data-avatar-color]').forEach(swatch => swatch.onclick = () => save(() => `color:${swatch.dataset.avatarColor}`, '已换成纯色头像'));
    const upload = box.querySelector<HTMLInputElement>('[data-avatar-edit]')!;
    upload.onchange = () => { const file = upload.files?.[0]; if (file) void save(() => shrink(file), '头像已更换'); };
    box.querySelector<HTMLButtonElement>('[data-avatar-reset]')!.onclick = () => save(() => null, '已恢复默认头像');
  });
}

/// 你和群聊（含项目）的自定义头像；没换过就画默认的「你」和群聊图标。
let ownAvatars: { user: string | null; conversations: Record<string, string> } = { user: null, conversations: {} };
async function loadOwnAvatars() {
  try { ownAvatars = await invoke<typeof ownAvatars>('own_avatars'); } catch { /* 用默认头像 */ }
}
function customFace(value: string | null | undefined, inner: string, size = '', kind = '') {
  if (value && /^color:#[0-9a-f]{6}$/i.test(value)) return `<span class="avatar solid ${kind} ${size}" style="background:${value.slice(6)}" aria-hidden="true">${inner}</span>`;
  if (value && /^data:image\/[a-z+]+;base64,[A-Za-z0-9+/=]+$/.test(value)) return `<span class="avatar albion-portrait ${kind} ${size}" style="background-image:url('${value}')" aria-hidden="true"></span>`;
  return '';
}
function ownFace(size = '') {
  return customFace(ownAvatars.user, '你', size) || (size ? `<span class="avatar own-avatar ${size}" aria-hidden="true">你</span>` : '<span class="system-avatar">你</span>');
}
function groupFace(id: string, size = '', members: string[] = []) {
  // 没自定头像的群：前两位成员的头像叠在一起，比灰色通用图标认得出是谁。
  const pair = members.slice(0, 2).map(globalMember).filter(Boolean);
  const fallback = pair.length === 2 ? `<span class="avatar group-avatar paired ${size}">${pair.map(agent => avatar(agent!)).join('')}</span>` : `<span class="avatar group-avatar ${size}">${icon('group')}</span>`;
  return customFace(ownAvatars.conversations[id], icon('group'), size, 'group-avatar') || fallback;
}

/// 改成员名（全局）：卡片标题就地变输入框，回车或点开保存，Esc 放弃，清空恢复默认名。
function wireAgentRename() {
  main.querySelectorAll<HTMLButtonElement>('[data-rename-agent]').forEach(button => button.onclick = () => {
    const card = button.closest<HTMLElement>('.service-card')!;
    const title = card.querySelector<HTMLElement>('[data-agent-name]')!;
    const id = button.dataset.renameAgent!;
    const input = Object.assign(document.createElement('input'), { className: 'agent-name-input', value: globalMember(id).name, maxLength: 20 });
    input.setAttribute('aria-label', '成员名');
    title.replaceWith(input); input.focus(); input.select();
    let done = false;
    const finish = async (save: boolean) => {
      if (done) return; done = true;
      const name = input.value.trim();
      if (save && name !== globalMember(id).name) {
        try { const saved = await invoke<string>('rename_agent', { agentId: id, name }); toast(`已改名为「${saved}」`); await reloadAgents(); return; }
        catch (error) { toast(errorText(error), true); }
      }
      input.replaceWith(title);
    };
    input.addEventListener('keydown', event => { if (event.key === 'Enter') { event.preventDefault(); void finish(true); } if (event.key === 'Escape') { event.preventDefault(); void finish(false); } });
    input.addEventListener('blur', () => void finish(true));
  });
}

function wireSetup() {
  const host = { escape, open: openModal, modal, toast };
  main.querySelector('#setup-rescan')?.addEventListener('click', async () => { try { await scanAgents(); paintSetup(); toast('已重新扫描本机'); } catch (error) { toast(errorText(error), true); } });
  main.querySelector<HTMLInputElement>('#auto-connect')?.addEventListener('change', event => setAutoConnect((event.target as HTMLInputElement).checked));
  main.querySelector('#setup-connect-all')?.addEventListener('click', async event => {
    const button = event.currentTarget as HTMLButtonElement; button.disabled = true; button.textContent = '正在接入…';
    for (const env of scanned()) if (env.installed && runtimes[env.id]?.connection !== 'connected') await connectAgent(env.id);
    if (button.isConnected) { button.disabled = false; button.textContent = '接入已安装的成员'; }
  });
  main.querySelectorAll<HTMLButtonElement>('[data-agent-install]').forEach(button => button.onclick = () => confirmInstall(button.dataset.agentInstall!, host, () => toast('装好后回到这里点「重新扫描」')));
  main.querySelectorAll<HTMLButtonElement>('[data-agent-setup]').forEach(button => button.onclick = () => void runSetup(button.dataset.agentSetup!, host));
  main.querySelectorAll<HTMLButtonElement>('[data-companion-config]').forEach(button => button.onclick = () => void companionDialog({ ...host, saved: reloadAgents }).catch(error => toast(errorText(error), true)));
}

/// 陪伴改了名字、头像后重新取成员名单，侧栏与当前页一起更新。
async function reloadAgents() {
  [agents] = await Promise.all([invoke<Agent[]>('list_agents'), invoke<string>('leader_name').then(setLeader)]);
  await refreshList();
  if (screen === 'services') renderServices(); else if (selectedId) await selectConversation(selectedId);
}

/// 启动时自动接入：不弹连接成功的提示，失败也只在服务页显示。
async function connectQuietly(agentId: string) {
  try { adoptRuntime(await invoke<RuntimeSnapshot>(`connect_${harnessKey(agentId)}`), agentId); updateRuntimeControls(); if (screen === 'services') renderServices(); }
  catch { /* 留给服务页的状态行 */ }
}

async function boot() {  const controls = document.querySelectorAll<HTMLButtonElement>('#new-conversation, #service-link, #archive-filter, [data-filter]');
  controls.forEach(button => { button.disabled = true; });
  document.querySelector<HTMLInputElement>('#search')!.disabled = true;
  // 桌面窗口靠 Tauri 拿数据；手机/别的电脑靠网关，条件是地址栏带过令牌（或之前存过）。
  if (!isTauri() && !hasRemoteToken()) {
    main.innerHTML = `<div class="no-selection">${brand}<h1>请从桌面同席的「远程访问」打开带令牌的地址。</h1><p>这个页面需要桌面应用提供本地数据存储。<br>运行 Agent Hub.exe，或使用 npm run desktop。</p>${isShell ? '<button type="button" class="secondary" id="repair-pair">重新配对</button>' : ''}</div>`;
    document.querySelector<HTMLButtonElement>('#new-conversation')!.disabled = true;
    document.querySelector<HTMLButtonElement>('#service-link')!.disabled = true;
    // 薄壳里没有地址栏可改、也换不掉令牌：给一个回配对页重新配对的出口。手机浏览器和桌面窗口不显示它。
    document.querySelector<HTMLButtonElement>('#repair-pair')?.addEventListener('click', () => { location.href = REPAIR_URL; });
    return;
  }
  try {
    if (!eventSubscribed) {
      for (const agentId of ['codex-win', 'hermes-win', 'dsh-win', 'claude-win', 'opencode-win', 'antigravity-win', 'albion-wsl']) {
        // 状态事件只是「有变化」的通知（后端 state_events），快照自己取：同一成员只留一个请求在路上，路上又来通知就取完再取一次。
        let pulling: 'idle' | 'busy' | 'again' = 'idle';
        const pull = () => {
          if (pulling !== 'idle') { pulling = 'again'; return; }
          pulling = 'busy';
          void invoke<RuntimeSnapshot>(`${harnessKey(agentId)}_status`).then(onState).catch(() => {}).finally(() => { const again = pulling === 'again'; pulling = 'idle'; if (again) pull(); });
        };
        pullRuntime[agentId] = pull;
        const onState = (snapshot: RuntimeSnapshot) => {
          const old = runtimes[agentId];
          if (!adoptRuntime(snapshot, agentId)) return;
          updateRuntimeControls();
          if (screen === 'services' && old.connection !== snapshot.connection) renderServices();
          for (const active of runsOf(snapshot)) {
            if (detail?.project_agent_chats?.some(chat => chat.conversation_id === active.conversation_id)) {
              const completed = (active.tool_events || []).filter(tool => tool.status !== 'running');
              const stamp = `${active.id}:${active.status}:${completed.map(tool => `${tool.event_id}:${tool.status}:${tool.output?.length}`).join('|')}`;
              if ((completed.length || !liveRun(active)) && projectChatRefreshStamp[active.conversation_id] !== stamp) {
                projectChatRefreshStamp[active.conversation_id] = stamp;
                void refreshProjectAgentChat(active.conversation_id);
              }
            }
            // 每个会话的运行各自收尾：结束时刷新列表并重新载入正在看的会话。
            const final = `${active.id}:${active.status}`;
            if (!liveRun(active) && lastFinalRuns[`${agentId}:${active.conversation_id}`] !== final) {
              const first = lastFinalRuns[`${agentId}:${active.conversation_id}`] === undefined && !lastFinalSeeded.has(agentId);
              lastFinalRuns[`${agentId}:${active.conversation_id}`] = final;
              if (first) continue;
              void refreshList().then(() => { if (screen === 'chat' && selectedId === active.conversation_id) return selectConversation(selectedId); }).catch(error => toast(errorText(error), true));
              if (active.error) toast(active.error, true);
            }
          }
          lastFinalSeeded.add(agentId);
        };
        await listen(`${harnessKey(agentId)}-state`, pull);
      }
      await listen<{ conversation_id: string; agent_id: string }[]>('cli-handoffs', event => adoptCliHandoffs(event.payload));
      await listen<{ conversation_id: string; agent_id: string; imported: number }>('cli-returned', event => cliReturned(event.payload.conversation_id, event.payload.agent_id, event.payload.imported));
      await listen<{ revision: number; discussion: Discussion }>('discussion-state', event => {
        if (event.payload.revision < discussionRevision) return;
        discussionRevision = event.payload.revision;
        adoptDiscussion(event.payload.discussion);
        if (!discussionBusy(event.payload.discussion)) {
          void refreshList().then(() => { if (screen === 'chat' && selectedId === event.payload.discussion.conversation_id) return selectConversation(selectedId); }).catch(error => toast(errorText(error), true));
        }
      });
      // 主脑派活、成员交回：项目群的进展摘要跟着刷新。
      await listen<number>('brain-wrap-up', () => toast(`${ld(0, 1)}正在写交接，写完自动退出（最多两分钟）；要立即退出再关一次`));
      await listen<string>('brain-state', event => {
        scheduleInquiryRefresh(event.payload);
        scheduleBrainJobsRefresh(event.payload);
        if (screen === 'chat' && selectedId === event.payload && detail?.project && activeProjectModule === 'team') void selectConversation(selectedId).catch(error => toast(errorText(error), true));
      });
      // 手机断线重连后补一次完整状态：断线期间的事件（包括模型表的变化）收不到了。
      onRemoteReconnect(() => Object.values(pullRuntime).forEach(pull => pull()));
      eventSubscribed = true;
    }
    // 这些读取互不依赖：并行发出去，手机上每个串行往返都是几十到几百毫秒。
    const harnesses = ['codex-win', 'hermes-win', 'dsh-win', 'claude-win', 'opencode-win', 'antigravity-win', 'albion-wsl'];
    const [snapshots, discussion, agentList, appInfo, handoffs] = await Promise.all([
      Promise.all(harnesses.map(agentId => invoke<RuntimeSnapshot>(`${harnessKey(agentId)}_status`))),
      invoke<Discussion | null>('discussion_status'),
      invoke<Agent[]>('list_agents'),
      invoke<AppInfo>('app_info'),
      invoke<{ conversation_id: string; agent_id: string }[]>('cli_handoffs'),
      loadOwnAvatars(),
      invoke<string>('leader_name').then(setLeader),
    ]);
    harnesses.forEach((agentId, index) => adoptRuntime(snapshots[index], agentId));
    latestDiscussion = discussion; agents = agentList; info = appInfo;
    document.querySelector('#app-version')!.textContent = info.version;
    if (!isRemote) void checkUpdate(true);
    if (!isRemote) window.setInterval(() => void checkUpdate(true), 60 * 60 * 1000);
    document.querySelector('#app-version')!.addEventListener('click', () => appUpdate ? openUpdate(appUpdate) : void checkUpdate());
    updateMemberCount();
    adoptCliHandoffs(handoffs);
    await refreshList();
    const initial = conversations.find(conversation => conversation.id === selectedId) || conversations.find(conversation => conversation.kind === 'group') || conversations[0];
    if (initial) await selectConversation(initial.id); else renderChat();
    controls.forEach(button => { button.disabled = false; });
    document.querySelector<HTMLInputElement>('#search')!.disabled = false;
    // 后台扫描并接入本机的成员；一个都没找到的新用户，第一次直接带到接入页。
    if (!isRemote && info?.autoconnect !== false) void autoConnect(id => runtimes[id]?.connection === 'connected', connectQuietly).then(() => {
      let onboarded = false;
      try { onboarded = localStorage.getItem('hub.onboarded') === '1'; localStorage.setItem('hub.onboarded', '1'); } catch { /* 没有存储就每次都不打扰 */ onboarded = true; }
      if (!onboarded && scanned().length && !scanned().some(env => env.installed)) { renderServices(); toast('还没在本机找到任何 agent：在「接入成员」里一键安装'); }
    });
  } catch (error) {
    main.innerHTML = `<div class="no-selection"><h1>本地工作空间未能打开。</h1><p>${escape(errorText(error))}</p><button id="retry-boot" class="primary">重试</button></div>`;
    main.querySelector('#retry-boot')!.addEventListener('click', () => void boot());
  }
}

// 启动加载页（index.html 的 #splash）：首屏画出来或报错后淡出；「重试」再跑 boot 时它已经不在了。
void boot().finally(() => {
  const splash = document.querySelector<HTMLElement>('#splash');
  splash?.classList.add('done');
  window.setTimeout(() => splash?.remove(), 320);
});
