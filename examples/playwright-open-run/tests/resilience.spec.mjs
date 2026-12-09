import { test, expect } from '@playwright/test';

test.describe('Playwright 看门狗抗挂死套件', () => {
  test('挂死前正常浏览器用例', async ({ page }) => {
    await page.setContent('<div id="ok">before</div>');
    await expect(page.locator('#ok')).toHaveText('before');
  });

  test('模拟浏览器永久挂死触发服务端看门狗', async ({ page }) => {
    await page.setContent('<div id="hang">hanging...</div>');
    const secs = Number(process.env.DEMO_PW_HANG_SECS || '0');
    if (secs > 0) {
      await page.waitForTimeout(secs * 1000);
    }
    await expect(page.locator('#hang')).toBeVisible();
  });

  test('挂死强杀后同批后续用例无损续跑', async ({ page }) => {
    await page.setContent('<div id="after">rescued</div>');
    await expect(page.locator('#after')).toHaveText('rescued');
  });
});
