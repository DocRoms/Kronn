// The Spanish interface says « tú » to the person (Confirma, introduce, espera):
// the code dialog, the collection actions and the variable reveals never switch
// to « usted ».
import { describe, it, expect } from 'vitest';
import { dictionaries } from '../i18n/testing';

const USTED = /\b(Espere|espere|Vuelva|vuelva|use un|Use un|Introduzca|introduzca|Pulse|pulse|Compruebe|compruebe|Intente|Haga|Elija|elija|Seleccione|seleccione|Abra|Revise|revise|Asegúrese|Inténtelo|usted)\b/u;
const AREAS = ['strongConfirm.', 'collection.', 'executionVariables.'];

describe('Spanish strings say « tú »', () => {
  it('in the code dialog, the collection actions and the variable reveals', () => {
    const es = dictionaries.es as Record<string, string>;
    const checked = Object.entries(es).filter(([key]) => AREAS.some(area => key.startsWith(area)));
    expect(checked.length).toBeGreaterThan(100);
    expect(checked.filter(([, text]) => USTED.test(text)).map(([key, text]) => `${key}: ${text}`)).toEqual([]);
  });

  it('knows a « usted » sentence when it sees one', () => {
    expect(USTED.test('Espere unos minutos, o use un código de recuperación, y vuelva a intentarlo.')).toBe(true);
    expect(USTED.test('Espera unos minutos, o usa un código de recuperación, y vuelve a intentarlo.')).toBe(false);
    expect(USTED.test('Permitir que Codex use esta herramienta')).toBe(false);
  });
});
