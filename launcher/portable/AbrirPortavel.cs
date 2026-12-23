using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Windows.Forms;

internal static class AbrirPortavel
{
    [STAThread]
    private static int Main(string[] args)
    {
        var application = Assembly.GetExecutingAssembly();
        var version = application.GetName().Version;
        var root = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "lx_amd-portavel-publico");
        var updates = new AtualizacaoPortavel(root, version);
        string command = args.Length == 0 ? "" : args[0];
        bool quiet = command == "--extrair" || command == "--verificar-atualizacao";

        try
        {
            if (command == "--verificar-atualizacao")
            {
                Process.GetCurrentProcess().PriorityClass = ProcessPriorityClass.BelowNormal;
                updates.Verificar(false);
                return 0;
            }

            using (var contents = application.GetManifestResourceStream("lx_amd.zip"))
                updates.ExtrairVersaoEmbutida(contents);

            switch (command)
            {
                case "--extrair":
                    return 0;
                case "--atualizar":
                    MessageBox.Show(updates.Verificar(true), "Atualização do lx_amd");
                    return 0;
                case "--usar-esta-versao":
                    updates.UsarEmbutida();
                    return 0;
                case "--voltar":
                    MessageBox.Show(updates.Voltar(), "Versão do lx_amd");
                    return 0;
                case "--instalar-atualizacao":
                    if (args.Length != 3)
                        throw new ArgumentException("Informe o manifesto assinado e o pacote de atualização.");
                    MessageBox.Show(updates.InstalarArquivo(args[1], args[2]), "Atualização do lx_amd");
                    return 0;
                case "":
                    break;
                default:
                    throw new ArgumentException("Opção inválida do lx_amd.");
            }

            string folder = updates.PastaAtiva();
            Environment.SetEnvironmentVariable("LX_AMD_PORTABLE_EXE", application.Location);
            Process.Start(new ProcessStartInfo(Path.Combine(folder, "Abrir-lx_amd.cmd"))
            {
                UseShellExecute = true,
                WorkingDirectory = folder,
                WindowStyle = ProcessWindowStyle.Hidden
            });
            if (updates.PodeVerificar())
            {
                try
                {
                    Process.Start(new ProcessStartInfo(application.Location, "--verificar-atualizacao")
                    {
                        UseShellExecute = false,
                        CreateNoWindow = true
                    });
                }
                catch (System.ComponentModel.Win32Exception) { }
            }
            return 0;
        }
        catch (Exception error)
        {
            if (!quiet)
                MessageBox.Show(error.Message, "lx_amd portátil", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
    }
}
