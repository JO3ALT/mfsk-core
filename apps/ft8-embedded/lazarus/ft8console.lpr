program Ft8Console;
{$mode objfpc}{$H+}
uses Interfaces, Forms, ConsoleWindow;
begin
  Application.Initialize;
  Application.CreateForm(TFt8Console, Console);
  Application.Run;
end.
