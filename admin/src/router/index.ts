import { ref } from 'vue';
import LoginView from '../views/LoginView.vue';
import { createRouter, createWebHashHistory } from 'vue-router';
import {
  DataAnalysis,
  User,
  Connection,
  Monitor,
  Setting,
  Box,
  Lock,
  Key,
  Coin,
  Document,
  Switch,
  Share,
  Tickets,
  Guide,
} from '@element-plus/icons-vue';
import { useAuthStore } from '../stores/auth';
import { useAdminStore } from '../stores/admin';

const invitations = () => import('../views/InvitationsView.vue');
const forwards = () => import('../views/PortForwardsView.vue');
export const sections = [
  {
    section: '工作台',
    pages: [
      {
        path: 'overview',
        title: '运行概览',
        icon: DataAnalysis,
        component: () => import('../views/OverviewView.vue'),
      },
    ],
  },
  {
    section: '资源管理',
    pages: [
      {
        path: 'nodes',
        title: '节点管理',
        icon: Connection,
        component: () => import('../views/NodesView.vue'),
      },
      {
        path: 'devices',
        title: '设备与地址',
        icon: Monitor,
        component: () => import('../views/DevicesView.vue'),
      },
      {
        path: 'address-pools',
        title: '地址池',
        icon: Coin,
        component: () => import('../views/AddressPoolsView.vue'),
      },
      {
        path: 'settings',
        title: '网络配置',
        icon: Setting,
        component: () => import('../views/SettingsView.vue'),
      },
    ],
  },
  {
    section: '访问控制',
    pages: [
      {
        path: 'users',
        title: '用户管理',
        icon: User,
        component: () => import('../views/UsersView.vue'),
      },
      { path: 'invitations', title: '邀请码', icon: Key, component: invitations },
      {
        path: 'invitation-registrations',
        title: '邀请记录',
        icon: Tickets,
        component: invitations,
        props: { records: true },
      },
    ],
  },
  {
    section: '端口转发',
    pages: [
      {
        path: 'port-forward-entries',
        title: '公网入口',
        icon: Guide,
        component: forwards,
        props: { section: 'entries' },
      },
      {
        path: 'port-forward-policies',
        title: '转发授权',
        icon: Share,
        component: () => import('../views/PortForwardPoliciesView.vue'),
      },
      {
        path: 'port-forwards',
        title: '转发租约',
        icon: Switch,
        component: forwards,
        props: { section: 'allocations' },
      },
    ],
  },
  {
    section: '运维管理',
    pages: [
      {
        path: 'diagnostics',
        title: '客户端日志',
        icon: Document,
        component: () => import('../views/DiagnosticsView.vue'),
      },
      {
        path: 'client-releases',
        title: '客户端版本',
        icon: Box,
        component: () => import('../views/ClientReleasesView.vue'),
      },
    ],
  },
  {
    section: '账户',
    pages: [
      {
        path: 'account',
        title: '账号安全',
        icon: Lock,
        component: () => import('../views/AccountView.vue'),
      },
    ],
  },
];

export const navigationFailed = ref(false);
export const router = createRouter({
  history: createWebHashHistory(),
  scrollBehavior: () => ({ top: 0 }),
  routes: [
    {
      path: '/login',
      component: LoginView,
      meta: { title: '登录', public: true },
    },
    {
      path: '/',
      component: () => import('../layouts/AdminLayout.vue'),
      children: [
        { path: '', redirect: '/overview' },
        ...sections.flatMap(({ section, pages }) =>
          pages.map((page) => ({
            path: page.path,
            component: page.component,
            props: 'props' in page ? page.props : undefined,
            meta: { title: page.title, section },
          })),
        ),
        {
          path: ':pathMatch(.*)*',
          component: () => import('../views/NotFoundView.vue'),
          meta: { title: '页面不存在', section: '控制台' },
        },
      ],
    },
  ],
});
router.beforeEach((to) => {
  const auth = useAuthStore();
  if (auth.session && Date.parse(auth.session.expires_at) <= Date.now()) {
    auth.logout('会话已到期，请重新登录');
    useAdminStore().clear();
  }
  if (!to.meta.public && !auth.authenticated) return '/login';
  if (auth.session?.must_change_password && to.path !== '/account') return '/account';
  if (to.path === '/login' && auth.authenticated) return '/overview';
});
router.onError(() => {
  navigationFailed.value = true;
});
router.afterEach((to, _from, failure) => {
  if (failure) return;
  navigationFailed.value = false;
  document.title = `${to.meta.title ?? '控制台'} · Pmman Network`;
});
