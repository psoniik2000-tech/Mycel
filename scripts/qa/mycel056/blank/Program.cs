using Microsoft.Web.WebView2.WinForms;
using Microsoft.Web.WebView2.Core;
using System.Drawing;
using System.Windows.Forms;

internal static class Program
{
    [System.STAThread]
    private static void Main()
    {
        Application.SetHighDpiMode(HighDpiMode.PerMonitorV2);
        using var form = new Form { Text = "QA empty WebView2", ClientSize = new Size(1100,720) };
        using var view = new WebView2 { Dock = DockStyle.Fill };
        form.Controls.Add(view);
        form.Shown += async (_, _) =>
        {
            var data = System.Environment.GetEnvironmentVariable("WEBVIEW2_USER_DATA_FOLDER");
            var runtime = System.Environment.GetEnvironmentVariable("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER");
            var env = await CoreWebView2Environment.CreateAsync(runtime, data);
            await view.EnsureCoreWebView2Async(env);
            view.CoreWebView2.Navigate("about:blank");
        };
        Application.Run(form);
    }
}
