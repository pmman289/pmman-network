import type { FormItemRule } from 'element-plus';
import { validPassword, validUsername } from '../utils/validation';

export const usernameRules: FormItemRule[] = [
  { required: true, message: '请输入用户名', trigger: 'blur' },
  {
    validator: (_rule, value: string, done) =>
      done(
        validUsername(value)
          ? undefined
          : new Error('请使用 1–64 位字母、数字、点、短横线或下划线，不能仅为 . 或 ..'),
      ),
    trigger: 'blur',
  },
];
export const passwordRules: FormItemRule[] = [
  { required: true, message: '请输入密码', trigger: 'blur' },
  {
    validator: (_rule, value: string, done) =>
      done(validPassword(value) ? undefined : new Error('密码长度应为 6 至 256 个 UTF-8 字节')),
    trigger: 'blur',
  },
];
export function repeatPassword(original: () => string): FormItemRule[] {
  return [
    { required: true, message: '请再次输入密码', trigger: 'blur' },
    {
      validator: (_rule, value: string, done) =>
        done(value === original() ? undefined : new Error('两次输入的密码不一致')),
      trigger: 'blur',
    },
  ];
}
