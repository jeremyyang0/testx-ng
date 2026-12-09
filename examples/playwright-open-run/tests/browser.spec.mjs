import { test, expect } from '@playwright/test';

const DEMO_HTML = `
<!doctype html>
<html lang="zh-CN">
  <head><meta charset="utf-8"><title>TestX NG Playwright Demo</title></head>
  <body>
    <h1 id="title">TestX NG 控制台</h1>
    <button id="inc" onclick="const el=document.getElementById('cnt'); el.textContent=String(Number(el.textContent)+1);">加一</button>
    <span id="cnt">0</span>
    <input id="kw" placeholder="搜索框" />
    <div id="echo"></div>
    <script>
      document.getElementById('kw').addEventListener('input', (e) => {
        document.getElementById('echo').textContent = '关键词: ' + e.target.value;
      });
    </script>
  </body>
</html>
`;

test.describe('Playwright 真实浏览器套件', () => {
  test('页面标题与 DOM 渲染正确', async ({ page }) => {
    await page.setContent(DEMO_HTML);
    await expect(page).toHaveTitle('TestX NG Playwright Demo');
    await expect(page.locator('#title')).toHaveText('TestX NG 控制台');
  });

  test('点击按钮计数器递增', async ({ page }) => {
    await page.setContent(DEMO_HTML);
    await page.click('#inc');
    await page.click('#inc');
    await expect(page.locator('#cnt')).toHaveText('2');
  });

  test('输入框联动回显校验', async ({ page }) => {
    await page.setContent(DEMO_HTML);
    await page.fill('#kw', 'open-run-v1.2');
    await expect(page.locator('#echo')).toHaveText('关键词: open-run-v1.2');
  });

  test('动态元素可见性校验', async ({ page }) => {
    await page.setContent(DEMO_HTML);
    await expect(page.locator('#inc')).toBeVisible();
    await expect(page.locator('#kw')).toBeEditable();
  });

  test('可控失败用例（用于重跑验证）', async ({ page }) => {
    await page.setContent(DEMO_HTML);
    if (process.env.DEMO_PW_FAIL === '1') {
      await expect(page.locator('#cnt')).toHaveText('999', { timeout: 500 });
    }
    await expect(page.locator('#cnt')).toHaveText('0');
  });

  test.skip('演示跳过用例', async ({ page }) => {
    await page.setContent(DEMO_HTML);
  });
});
